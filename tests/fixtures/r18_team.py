"""Exercise the team UI with the authenticated R17 browser, TLS MCP and active guide."""
import http.server
import json
import threading
import time


class Models(http.server.BaseHTTPRequestHandler):
    seen=[]
    overlap=threading.Barrier(2,timeout=5)
    hold=threading.Event()
    started=threading.Event()

    def do_POST(self):
        data=json.loads(self.rfile.read(int(self.headers['Content-Length'])))
        self.seen.append(data)
        assert len(data['messages'])==1 and 'SECRET' not in str(data)
        prompt=data['messages'][0]['content']
        if 'slow-test' in prompt:
            self.started.set()
            self.hold.wait(6)
            text='cancelled reply'
        elif 'plan-team' in prompt and 'alpha-only' not in prompt and 'beta-only' not in prompt and 'join-team' not in prompt:
            text=json.dumps({'agents':[{'role':'Аналитик','task':'alpha-only','tier':'t1'},
                                       {'role':'Редактор','task':'beta-only','tier':'t2'}]})
        elif 'join-team' in prompt:
            assert 'alpha-answer' in prompt and 'beta-answer' in prompt and 'tools' not in data
            text='Общий вывод готов'
        elif 'relay-team' in prompt:
            assert 'alpha-answer' in prompt and 'beta-only' in prompt and 'alpha-only' not in prompt
            text='Рецензия готова'
        elif 'tools' in data:
            assert data['tools'][0]['function']['name']=='m0_peer_echo'
            assert 'Review release notes before updating.' in prompt
            text=None
        elif 'invalid-plan' in prompt:
            text='{"agents":[{"role":"X","task":"Y","tier":"t2","selected":[{}]}]}'
        else:
            assert 'Review release notes' not in prompt
            assert ('alpha-only' in prompt) != ('beta-only' in prompt)
            self.overlap.wait()
            text='alpha-answer' if 'alpha-only' in prompt else 'beta-answer'
        if text is not None:
            delta,reason={'content':text},'stop'
        else:
            delta={'tool_calls':[{'index':0,'type':'function','id':'call_team',
                'function':{'name':'m0_peer_echo','arguments':json.dumps({'text':'агент'})}}]}
            reason='tool_calls'
        self.send_response(200)
        self.send_header('Content-Type','text/event-stream');self.end_headers()
        for chunk in [{'choices':[{'index':0,'delta':delta,'finish_reason':None}]},
                      {'choices':[{'index':0,'delta':{},'finish_reason':reason}]},
                      {'choices':[],'usage':{'prompt_tokens':14,'completion_tokens':9,'total_tokens':23}}]:
            self.wfile.write(('data: '+json.dumps(chunk)+'\n\n').encode())
        self.wfile.write(b'data: [DONE]\n\n')


def exercise_team(page,post,ok,calls):
    with http.server.ThreadingHTTPServer(('127.0.0.1',0),Models) as peer:
        threading.Thread(target=peer.serve_forever,daemon=True).start()
        base=f'http://127.0.0.1:{peer.server_port}/v1'
        config=ok('provider')
        provider=dict(kind='local',base_url=base,models=config['models'])
        ok('save_provider',**provider,limit=config['limit'],max_output=1024,allow_public=True)
        ok('ctl.budget',kind='tool',expected=2,limit=3,offline=True)
        dest=dict(kind='local',base_url=base,model=config['models']['t2'])
        public={'class':'public'}
        request=dict(goal='invalid-plan',tier='t2',destination=dest,max_output=512)
        assert post('team.plan',**request).status>=400 and not Models.seen
        assert post('panel.batch',calls=[]).status==400
        assert post('team.plan',**request,**public).json()=={'error':'invalid_plan'}
        assert len(Models.seen)==1 and ok('team.status') is None
        page.set_default_timeout(15000)
        page.click('[data-page=chat]')
        page.fill('#draft','Используй сабагентов для проверки')
        page.click('#send')
        assert page.input_value('#team-goal')=='Используй сабагентов для проверки'
        page.click('[data-page=chat]')
        page.fill('#draft','/team plan-team')
        page.click('#send')
        assert page.input_value('#team-goal')=='plan-team'
        assert not page.locator('#toast').is_visible()
        assert len(Models.seen)==1
        page.check('#team-consent');page.click('#team-plan')
        page.locator('.team-agent').nth(1).wait_for()
        assert len(Models.seen)==2 and not page.is_checked('#team-consent')
        page.screenshot(path='target/r18-plan.png',full_page=True)
        page.set_viewport_size({'width':390,'height':844})
        assert page.evaluate('document.documentElement.scrollWidth <= innerWidth')
        page.screenshot(path='target/r18-mobile.png',full_page=True)
        page.set_viewport_size({'width':1400,'height':930})
        page.check('#team-consent');page.click('#team-run')
        page.wait_for_selector('#team-summary')
        summary=page.input_value('#team-summary')
        assert 'alpha-answer' in summary and 'beta-answer' in summary
        assert {c['model'] for c in Models.seen[2:]}=={config['models']['t1'],config['models']['t2']}
        assert len(Models.seen)==4
        page.fill('#team-summary','join-team\n'+summary)
        page.check('#team-join-consent');page.click('#team-join')
        page.get_by_text('Общий вывод готов',exact=True).first.wait_for()
        page.screenshot(path='target/r18-joined.png',full_page=True)
        reviewer=page.locator('.team-agent').nth(1)
        reviewer.get_by_text('Написать агенту',exact=True).click()
        reviewer.get_by_text('Ответ · Аналитик',exact=True).click()
        copied=reviewer.locator('textarea').input_value()
        assert 'alpha-answer' in copied and 'alpha-only' not in copied
        reviewer.locator('textarea').fill('relay-team '+copied)
        reviewer.locator('#team-send-consent-1').check()
        reviewer.locator('#team-send-1').click()
        page.get_by_text('Рецензия готова',exact=True).first.wait_for()
        page.click('[data-page=extensions]')
        page.wait_for_selector('#ext-url')
        def finish():
            deadline=time.monotonic()+12
            while time.monotonic()<deadline:
                group=ok('team.status')
                if group['status']!='running':
                    return group
                time.sleep(.1)
            raise AssertionError('team did not finish')
        group=finish();gid=group['id']
        assert group['agents'][1]['text']=='Рецензия готова'
        ok('team.clear',id=gid)
        server=ok('ext.list')['servers'][0]
        ref={'host':'web','digest':ok('ext.skills',host='web')[0]['digest']}
        doc=ok('ext.instructions',**ref)
        member=dict(role='Редактор',task='test tools',tier='t1',max_output=150,
                    selected=[dict(name='peer',revision=server['revision'],tool='echo')],
                    skill=dict(ref,text=doc))
        start=dict(goal='tool-team',parallel=1,provider=provider,agents=[member],**public)
        assert post('team.start',**dict(start,provider=dict(provider,base_url=base+'/old'))).status>=400
        assert post('team.start',**dict(start,agents=[dict(member,skill=dict(ref,text='altered'))])).status>=400
        assert len(Models.seen)==6
        page.click('[data-page=team]')
        page.fill('#team-goal','tool-team')
        card=page.locator('.team-agent').first
        card.get_by_label('Роль',exact=True).fill('Редактор')
        card.get_by_label('Задание',exact=True).fill('test tools')
        card.get_by_label('Лимит токенов',exact=True).fill('150')
        card.get_by_text('Инструменты и навык',exact=True).click()
        card.get_by_label('peer / echo',exact=False).check()
        card.get_by_text('Загрузить навыки',exact=True).click()
        card.get_by_role('combobox',name='Навык',exact=True).select_option(label='operations')
        card.get_by_text('Применить выбор',exact=True).click()
        card.get_by_text('Схемы для модели',exact=True).wait_for()
        assert 'Review release notes before updating.' in card.inner_text()
        page.check('#team-consent');page.click('#team-run')
        page.wait_for_selector('#team-execute-0')
        group=finish();ticket=group['agents'][0]['proposal']['ticket']
        assert len(calls)==1 and Models.seen[-1]['max_tokens']==150
        assert post('ext.execute',ticket=ticket).status>=400
        use=dict(id=group['id'],index=0,ticket=ticket)
        page.click('#team-execute-0')
        page.get_by_text('MCP вернул: агент',exact=True).wait_for()
        assert ok('team.status')['agents'][0]['result']=='MCP вернул: агент'
        page.click('[data-page=extensions]')
        page.wait_for_selector('#ext-url')
        assert len(calls)==2 and post('team.execute',**use).status>=400
        assert len(Models.seen)==7
        ok('team.clear',id=group['id'])
        slow=dict(member,skill=None,selected=[],task='slow-test')
        group=ok('team.start',**dict(start,agents=[slow,dict(slow,role='Другой')]))
        assert Models.started.wait(7)
        assert post('team.start',**start).status>=400
        ok('team.cancel',id=group['id']);Models.hold.set()
        group=finish()
        assert group['status']=='cancelled' and len(Models.seen)==8
        assert all(not a['text'] and not a.get('proposal') for a in group['agents'])
        assert ok('team.clear',id=group['id']) and ok('team.status') is None
        # Rejecting a proposal discards the ticket without spending a tool call.
        ok('team.start',**start)
        group=finish();pending=group['agents'][0]['proposal']['ticket']
        assert ok('team.reject',id=group['id'],index=0,ticket=pending)['agents'][0]['status']=='done'
        assert post('team.execute',id=group['id'],index=0,ticket=pending).status>=400
        assert len(calls)==2
        ok('team.clear',id=group['id'])
        from r19_loop import exercise_agent
        exercise_agent(page,post,ok,calls)
        assert ok('logout') and post('team.status').status==401 and post('agent.status').status==401
        peer.shutdown()
