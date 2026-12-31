"""No inference or internet outside the fixture; exercise the real owner gateway."""
import json
from pathlib import Path
import sys
import unittest
from unittest.mock import patch

sys.path.insert(0,str(Path(__file__).resolve().parent))
import r46_gateway
import guide


class Commands(unittest.IsolatedAsyncioTestCase):
    open = r46_gateway.Gateway.open
    core = r46_gateway.Gateway.core
    api = r46_gateway.Gateway.api
    asyncSetUp = r46_gateway.Gateway.asyncSetUp

    async def call(self,op,owner='owner',**data):
        async def core(name,args):
            if name=='panel.batch':
                self.assertEqual(len(args['calls']),1)
                self.assertNotIn('private-input',str(args))
                self.batches+=1
                return [dict(text=json.dumps(self.plan),tokens=7)]
            if name=='ctl.inbox':return dict(paused=False)
            if name=='panel.charge':
                self.charges+=1
                return True
            return await self.core(name,args)
        return await guide.handle('guide.'+op,data,self.jobs,self.bot,self.jobs.extensions,core,owner)

    async def local(self,text):
        return await self.call('local',text=text,session={})

    async def test_weather_failure_is_not_module_permission(self):
        self.batches=self.charges=0
        self.assertIn('город',(await self.local('Узнай погоду'))['reply'])
        result=await self.local('Какая сейчас погода в Москве?')
        self.assertIn('wttr.in',result['reply'])
        self.assertEqual(self.charges,0)
        with patch('owner_commands.forecast',side_effect=ValueError('bad')):
            with self.assertRaisesRegex(ValueError,'stale_review'):
                await self.call('lookup','other',ticket=result['lookup'])
            failed=await self.call('lookup',ticket=result['lookup'])
            self.assertNotIn('ticket',failed)
            self.assertIn('Не удалось',failed['reply'])
            with self.assertRaisesRegex(ValueError,'stale_review'):
                await self.call('lookup',ticket=result['lookup'])
        self.assertEqual((self.charges,self.batches),(1,0))
        self.assertEqual(self.db.execute('SELECT count(*) FROM owner_modules').fetchone()[0],0)

    async def test_owner_only_local_pipeline_and_restart(self):
        self.batches=0
        self.assertEqual((await self.local('Посчитай (2+3)*4'))['reply'],'20')
        self.assertEqual((await self.local('Переведи 2 км в м'))['reply'],'2000 м')
        self.assertIsNone(await self.local('Доброе утро'))
        spec=dict(text='Упорядочи уникальные строки',destination=self.status['current'],public=True)
        with self.assertRaises(ValueError):await self.call('ask',**spec,module=True)
        spec['text']='/модуль список: Упорядочи уникальные строки'
        self.plan=dict(steps=['dedupe','sort'])
        for bad in ('/модуль прогноз: узнай погоду','/модуль поиск: найди в интернете адрес'):
            result=await self.call('module',**dict(spec,text=bad))
            self.assertNotIn('ticket',result)
        self.assertEqual(self.batches,0)
        with self.assertRaises(ValueError):await self.call('ask',**spec)
        preview=await self.call('module',**spec)
        self.assertNotIn('список:',(await self.local('/модули'))['reply'])
        ticket=preview['ticket']
        with self.assertRaisesRegex(ValueError,'stale_review'):await self.call('apply','other',ticket=ticket)
        await self.call('apply',ticket=ticket)
        with self.assertRaisesRegex(ValueError,'stale_review'):await self.call('apply',ticket=ticket)
        self.db.close()
        self.open()
        self.assertEqual((await self.local('/запусти список: В\nА\nВ'))['reply'],'А\nВ')
        self.assertIn('список',(await self.call('module',**spec))['reply'])
        self.assertEqual(self.batches,1)
        self.plan=dict(steps=['sort','terminal_run'])
        with self.assertRaisesRegex(ValueError,'invalid_plan'):
            await self.call('module',**dict(spec,text='/модуль другой: Составь перечень'))
        self.assertNotIn('ticket',await self.local('Статистика текста: private-input'))
        removal=await self.local('/удали модуль список')
        await self.call('remove',ticket=removal['ticket'])
        self.assertNotIn('список:',(await self.local('/модули'))['reply'])


if __name__=='__main__':
    unittest.main(verbosity=2)
