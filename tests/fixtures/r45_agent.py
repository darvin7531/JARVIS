"""Saved cloud chat: approving a page read never approves disclosure."""
import json
import socket
from pathlib import Path
import sys
import tempfile
import unittest
from unittest.mock import patch

sys.path.insert(0,str(Path(__file__).resolve().parents[2]/"web"))
import cloud_chat
import web_browser
from agent import Agent
from extensions import Extensions
from sessions import Sessions

actual_available = web_browser.available
URL = "https://docs.example/page"
PAGE = "Version 3.2\nprivate marker"


class BrowserAgent(unittest.IsolatedAsyncioTestCase):
    def setUp(self):
        state = Path(self.enterContext(tempfile.TemporaryDirectory()))
        self.sessions = Sessions(state)
        self.addCleanup(self.sessions.db.close)
        self.agent = Agent(Extensions(state,"http://127.0.0.1"))
        self.online = True
        self.effects = []
        self.calls = []
        self.available = self.enterContext(patch.object(web_browser,"available",return_value=True))
        self.enterContext(patch.object(web_browser,"read",self.read))

    async def read(self,url):
        self.effects.append(url)
        return PAGE

    async def core(self,op,data):
        if op=="provider":
            return dict(configured=True,allow_public=True,blocked=False,has_key=True,kind="openai",
                        base_url="https://cloud.example",models=dict(t2="lab"),max_output=256)
        if op=="panel.online":
            return self.online
        if op=="panel.charge":
            self.effects.append(op)
            return True
        self.assertEqual(op,"panel.batch")
        call, = data["calls"]
        self.calls.append(call)
        if len(self.calls)==1:
            return [dict(proposal=dict(name="browser",arguments=dict(url=URL)))]
        return [dict(text="Version 3.2 [1]")]

    async def review(self,goal="Read "+URL):
        data = dict(text=goal,tier="t2",selected=[dict(builtin="browser")],autonomous=True,
                    destination=dict(kind="openai",base_url="https://cloud.example",model="lab"),
                    session=dict(id=None,revision=0,context=False))
        data["class"] = "public"
        run = await cloud_chat.start(self.agent,self.sessions,self.core,"owner",data)
        await self.agent.worker
        self.assertEqual(run["status"],"review",run)
        self.assertEqual(self.effects,[])
        first, = self.calls
        tool, = first["tools"]
        self.assertEqual(tool["name"],"browser")
        self.assertEqual(tool["inputSchema"]["properties"],dict(url=dict(type="string")))
        event, = run["events"]
        self.assertEqual(json.loads(event["arguments"]),dict(url=URL))
        return run

    async def approve(self,run):
        await self.agent.handle(self.core,"owner","agent.approve",dict(id=run["id"],ticket=run["ticket"]))
        await self.agent.worker

    async def test_denied_notes_are_not_an_uncertain_side_effect(self):
        async def core(op,data):
            if op=='ctl.notes':raise ValueError('memory_denied')
            if op=='panel.batch':return [dict(proposal=dict(name='memory',arguments=dict(query='AI')))]
            return await self.core(op,data)
        data=dict(text='Вспомни заметку',tier='t2',selected=cloud_chat.PUBLIC_TOOLS,autonomous=True,
                  destination=dict(kind='openai',base_url='https://cloud.example',model='lab'),
                  session=dict(id=None,revision=0,context=False))
        data['class']='public'
        run=await cloud_chat.start(self.agent,self.sessions,core,'owner',data)
        await self.agent.worker
        self.assertEqual(self.effects,['panel.charge'])
        self.assertEqual(run['error'],'memory_denied')

    async def test_owner_excerpt_is_not_a_public_fetch(self):
        run = await self.review()
        original = dict(id=run['id'],ticket=run['ticket'])
        await self.agent.handle(self.core,'owner','agent.approve',dict(original,excerpt='Selected in Chromium'))
        await self.agent.worker
        self.assertEqual((run['status'],run['events'][0]['result']),('share','Selected in Chromium'))
        self.assertEqual(self.effects,['panel.charge'])
        self.assertEqual(len(self.calls),1)
        with self.assertRaisesRegex(ValueError,'stale_review'):
            await self.agent.handle(self.core,'owner','agent.approve',original)
        self.assertEqual(self.effects,['panel.charge'])
        await self.agent.handle(self.core,'owner','agent.cancel',dict(id=run['id']))
        self.assertNotIn('Selected in Chromium',str(run))

    async def test_closed_socket_is_not_an_available_browser(self):
        run = await self.review()
        with tempfile.TemporaryDirectory() as tmp, patch.object(web_browser, 'SOCKET', Path(tmp)/'stale.sock'):
            with socket.socket(socket.AF_UNIX) as listener:
                listener.bind(str(web_browser.SOCKET))
                listener.listen()
            self.available.side_effect = actual_available
            await self.approve(run)
            self.assertEqual((run['status'],run.get('error')),('failed','disabled'))
            self.assertEqual(self.effects,[])

    async def test_private_question_cannot_trigger_anonymous_navigation(self):
        run = await self.review('Проверь баланс в моём личном кабинете '+URL)
        self.assertTrue(run['events'][0]['needs_tab'])
        request = dict(id=run['id'],ticket=run['ticket'])
        with self.assertRaisesRegex(ValueError,'stale_review'):
            await self.agent.handle(self.core,'owner','agent.approve',request)
        self.assertEqual(self.effects,[])
        await self.agent.handle(self.core,'owner','agent.approve',dict(request,excerpt='Owner selection'))
        await self.agent.worker
        self.assertEqual(run['status'],'share')
        self.assertEqual(self.effects,['panel.charge'])

    async def test_unreadable_page_can_continue_in_a_tab_without_repeat(self):
        run = await self.review()
        original = run['ticket']
        with patch.object(web_browser,'read',side_effect=ValueError('remote_failed')) as read:
            await self.approve(run)
            read.assert_awaited_once_with(URL)
        self.assertEqual(run['status'],'review')
        self.assertTrue(run['events'][0]['needs_tab'])
        self.assertNotEqual(run['ticket'],original)
        for ticket in (original,run['ticket']):
            with self.assertRaisesRegex(ValueError,'stale_review'):
                await self.agent.handle(self.core,'owner','agent.approve',dict(id=run['id'],ticket=ticket))
        await self.agent.handle(self.core,'owner','agent.approve',dict(id=run['id'],ticket=run['ticket'],excerpt='3.2'))
        await self.agent.worker
        self.assertEqual(run['status'],'share')
        self.assertEqual(self.effects,['panel.charge'])
        self.assertEqual(len(self.calls),1)

    async def test_unavailable_before_charge(self):
        extensions = self.agent.extensions
        self.assertIs((await extensions.handle(self.core,"owner","ext.list",{}))["browser"],True)
        run = await self.review()
        self.available.return_value = False
        self.assertNotIn("browser",await extensions.handle(self.core,"owner","ext.list",{}))
        with self.assertRaisesRegex(ValueError,"disabled"):
            extensions.catalog([dict(builtin="browser")])
        await self.approve(run)
        self.assertEqual((run["status"],run.get("error")),("failed","disabled"))
        self.assertEqual(self.effects,[])

    async def test_only_exact_url(self):
        for args in (dict(url="https://docs.example:443/page"),dict(url=URL,profile="private")):
            with self.subTest(args=args), self.assertRaises(ValueError):
                await self.agent.extensions.propose(self.core,"owner",dict(builtin="browser"),args)
        self.assertEqual(self.effects,[])

    async def test_local_only_before_charge(self):
        run = await self.review()
        self.online = False
        await self.approve(run)
        self.assertEqual((run["status"],run.get("error")),("failed","local_only"))
        self.assertEqual(self.effects,[])
        self.assertEqual(len(self.calls),1)

    async def test_only_shared_excerpt_reaches_model(self):
        run = await self.review()
        await self.approve(run)
        self.assertEqual(run["status"],"share",run)
        self.assertEqual(self.effects,["panel.charge",URL])
        self.assertEqual(run["events"][0]["result"],PAGE)
        self.assertEqual(len(self.calls),1)
        share = {"id":run["id"],"ticket":run["ticket"],"class":"public","text":"Version 3.2"}
        await self.agent.handle(self.core,"owner","agent.share",share)
        await self.agent.worker
        self.assertEqual(run["status"],"done",run)
        first, second = self.calls
        self.assertNotIn("observations",first)
        self.assertEqual(second["observations"],[dict(name="browser",arguments=dict(url=URL),result="Version 3.2")])
        self.assertNotIn("private marker",str(self.calls))
        self.assertEqual(self.effects,["panel.charge",URL])


if __name__=="__main__":
    unittest.main(verbosity=2)
