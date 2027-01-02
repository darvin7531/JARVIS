"""One public fact only available via the real Core memory tool, on a hosted runner."""
import asyncio
import json
import os
from pathlib import Path
import subprocess
import sys
import tempfile

sys.path.insert(0, str(Path(__file__).resolve().parents[2] / 'web'))
from agent import Agent
from extensions import Extensions
from sessions import Sessions
from jobs import Jobs


async def exercise(state):
    binary = 'target/debug/jarvis'
    root = state / 'core'
    subprocess.run([binary, 'setup', root, '--panel-public'], check=True)

    async def core(op, data):
        proc = await asyncio.create_subprocess_exec(binary, 'panel-api', root, state/'secrets',
            stdin=subprocess.PIPE, stdout=subprocess.PIPE)
        payload = json.dumps(dict(op=op, data=data)).encode()
        out, _ = await proc.communicate(payload)
        if op == 'chat':
            frames = [json.loads(line) for line in out.splitlines()]
            assert proc.returncode == 0 and 'ok' in frames[-1], frames[-1].get('error')
            return ''.join(frame['delta'] for frame in frames[:-1]), frames[-1]['ok']['tokens']
        response = json.loads(out)
        assert proc.returncode == 0, (op, response.get('error'))
        if op == 'panel.batch':
            print('R19 local model:', response['ok'])
        return response['ok']

    name = 'jarvis-tools:latest'
    url = 'http://127.0.0.1:11434/v1'
    await core('save_provider', dict(kind='local', base_url=url, max_output=256, limit=100000,
        models=dict.fromkeys(('t1','t2','t3'), name), allow_public=True))
    await core('ctl.budget', dict(kind='tool', expected=0, limit=7, offline=True))
    await core('ctl.register', dict(host='lab'))
    await core('ctl.note.add', dict(host='lab', text='Atlas launch code is 74623.', public=True))
    agent = Agent(Extensions(state, 'http://127.0.0.1:8787'))
    task = dict(goal='Call memory with query "Atlas". What is the Atlas launch code? '
                     'Answer with the number from the tool followed by the citation [1].',
                steps=1, tier='t2', destination=dict(kind='local',base_url=url,model=name),
                max_output=256, selected=[dict(builtin='memory',host='lab')],
                grants=[dict(index=0,arguments=dict(query='Atlas'))])
    task['class'] = 'public'
    run = await agent.handle(core, 'hosted', 'agent.start', task)
    await agent.worker
    assert run['status']=='done' and '74623' in run['answer'] and '[1]' in run['answer'], run
    assert len(run['events'])==1 and '74623' in run['events'][0]['shared']
    usage = (await core('ctl.summary', {}))['usage']
    assert usage['tool']['used']==1 and usage['inference']['used']==run['tokens']>0
    print('R19: local model selected memory, cited the stored fact and settled all turns')

    saved = Sessions(state)
    dest = task['destination']
    first = {'class':'public','tier':'t2','destination':dest,
             'text':'The two station names are Redwood and Marigold, in that order. Repeat the two names.'}
    commit = saved.begin(first,dict(id=None,revision=0,context=False))
    answer, first_tokens = await core('chat',first)
    assert 'Marigold' in answer, answer
    meta = commit(answer,first_tokens)
    await saved.close(None)
    saved = Sessions(state)
    follow = dict(first,text='What was the second station name? Answer only with its name.')
    commit = saved.begin(follow,dict(id=meta['id'],revision=meta['revision'],context=True))
    answer, second_tokens = await core('chat',follow)
    assert 'Marigold' in answer and 'Redwood' not in answer, answer
    assert commit(answer,second_tokens)['used']==1
    usage = (await core('ctl.summary', {}))['usage']
    assert usage['inference']['used']==run['tokens']+first_tokens+second_tokens
    await saved.close(None)
    print('R20: resumed and answered the follow-up from the reopened conversation:',answer)

    saved = Sessions(state)
    queue = Jobs(saved.db, agent.extensions, core, lambda:True)
    record, = await queue.add(dict(task=task,background=True,count=1,interval=0,at=0,after=[]),core)
    await saved.close(None)
    saved = Sessions(state)
    queue = Jobs(saved.db, agent.extensions, core, lambda:True)
    await queue.start(None)
    try:
        await asyncio.sleep(0)
        await queue.worker
        result = await queue.handle('jobs.open',dict(id=record['id']),core)
        assert result['status']=='done' and '74623' in result['answer'] and '[1]' in result['answer'],result
        assert result['events'][0]['auto'] and result['unread'] and result['tokens']>0
        after = (await core('ctl.summary', {}))['usage']
        assert after['tool']['used']==2 and after['inference']['used']==usage['inference']['used']+result['tokens']
        print('R22: reopened queue, ran native memory and delivered:',result['answer'])
        route = []
        for role, instructions in [('Dispatcher','Send the next specialist only this destination: Reykjavik.'),
                                   ('Receiver','Read the destination from the message. Reply only with the city name.')]:
            profile = await queue.handle('jobs.profile.save',dict(role=role,instructions=instructions,
                tier='t2',max_output=128,capacity=1,steps=1,host=''),core)
            route.append(dict(id=profile['id'],revision=profile['revision'],destination=dest))
        work = {'goal':'Pass the destination to the receiver and confirm it.', 'route':route,
                'class':'public','source':None,'background':True}
        outgoing, incoming = await queue.handle('jobs.assign',work,core)
        for row in (outgoing,incoming):
            while queue.get(row['id'])['status'] in ('queued','running'):
                await asyncio.sleep(.1)
        sender,receiver = [await queue.handle('jobs.open',dict(id=row['id']),core) for row in (outgoing,incoming)]
        assert sender['status']==receiver['status']=='done'
        assert receiver['brief']['source']['text']==sender['answer']
        assert all('reykjav' in row['answer'].lower() for row in (sender,receiver))
        settled = (await core('ctl.summary', {}))['usage']
        assert settled['inference']['used']==after['inference']['used']+sender['tokens']+receiver['tokens']
        assert settled['tool']['used']==after['tool']['used']
        print('R23: two specialist turns, received destination:',receiver['answer'])
        roles = []
        for name, fact in [('Origin','Oslo'),('Destination','Kyoto')]:
            profile = await queue.handle('jobs.profile.save',dict(role=name,
                instructions=f'The {name.lower()} city is {fact}. Report this city name.',
                tier='t2',max_output=128,capacity=1,steps=1,host=''),core)
            roles.append(dict(id=profile['id'],revision=profile['revision']))
        goal = ('Determine the origin and destination cities of the trip. Each specialist knows '
                'their own city and should report only that city independently. Combine both city names in the final answer.')
        draft = await queue.handle('jobs.plan',{'goal':goal,'profiles':roles,'class':'public',
            'destination':dest,'tier':'t2','max_output':256},core)
        rows = await queue.handle('jobs.launch',{'ticket':draft['ticket'],'class':'public','background':True},core)
        while any(queue.get(r['id'])['status'] in ('queued','running') for r in rows):
            await asyncio.sleep(.1)
        reports = [await queue.handle('jobs.open',dict(id=row['id']),core) for row in rows]
        assert len(reports)==3 and all(r['status']=='done' for r in reports),[(r['status'],r['error']) for r in reports]
        answer = reports[-1]['answer']
        assert all(city in answer.lower() for city in ('oslo','kyoto')),answer
        charged = (await core('ctl.summary', {}))['usage']
        assert charged['inference']['used']==settled['inference']['used']+draft['tokens']+sum(r['tokens'] for r in reports)
        assert charged['tool']['used']==settled['tool']['used']
        print('R24: proposed, verified and combined both cities:',answer)
        final = reports[-1]
        ref = dict(id=final['id'],revision=final['revision'])
        evidence = await queue.handle('jobs.evidence',ref,core)
        assert 'Origin' in evidence['summary'] and 'Destination' in evidence['summary']
        assert 'Kyoto' not in evidence['summary'] and 'Oslo' not in evidence['summary']
        edited = ('For a journey, two specialists reported the endpoints independently. '
                  'The coordinator checked the origin and destination separately before combining them. '
                  'Explain this procedure for the next journey in English.')
        lesson = await queue.handle('jobs.reflect',dict(ref,**{'text':edited,'class':'public','tier':'t2',
            'max_output':256,'destination':dest}),core)
        assert 'origin' in lesson['body'].lower() and 'destination' in lesson['body'].lower()
        assert all(city not in lesson['body'].lower() for city in ('oslo','kyoto'))
        # Approve only a fixed fixture instruction, never arbitrary generated content.
        content = ('---\nname: journey\ndescription: Journey planning\n---\n'
                   'For each journey ask Origin and Destination to report their cities independently.')
        preview = await agent.extensions.handle(core,'hosted','ext.preview',dict(host='lab',content=content))
        entry = await agent.extensions.handle(core,'hosted','ext.import',dict(ticket=preview['ticket']))
        key = dict(host='lab',digest=entry['digest'])
        await core('ctl.skill.approve',key)
        await core('ctl.skill.activate',key)
        options = await queue.handle('jobs.suggest',dict(host='lab',goal='Next journey'),core)
        assert options[0]['digest']==key['digest']
        follow = await queue.handle('jobs.plan',{'goal':'Plan the next journey using the approved guide.',
            'guide':dict(key,text=content),'profiles':roles,'class':'public','tier':'t2',
            'max_output':256,'destination':dest},core)
        assert {node['role'] for node in follow['nodes']}=={'Origin','Destination'}
        usage = (await core('ctl.summary', {}))['usage']
        assert usage['inference']['used']==charged['inference']['used']+lesson['tokens']+follow['tokens']
        assert usage['tool']['used']==charged['tool']['used']
        print('R25: local retrospective and follow-up plan with a reviewed Core skill OK')
        roles = []
        for role, host, instruction in [('Archive','lab',task['goal']),
                                        ('Location','','The launch site is Bremen. Report only the site name.')]:
            profile = await queue.handle('jobs.profile.save',dict(role=role,instructions=instruction,
                tier='t2',max_output=256,capacity=1,steps=1,host=host),core)
            ref = dict(id=profile['id'],revision=profile['revision'])
            if host:
                ref.update(selected=task['selected'],grants=task['grants'])
            roles.append(ref)
        goal = ('Determine the launch code and site for Atlas. Archive can retrieve the code, '
                'Location knows the site. Each should report its own fact independently. '
                'Combine the code and site in the final answer.')
        plan = await queue.handle('jobs.plan',{'goal':goal,'profiles':roles,'class':'public',
            'destination':dest,'tier':'t2','max_output':256},core)
        rows = await queue.handle('jobs.launch',{'ticket':plan['ticket'],'class':'public','background':True,
            'auto':True,'checkpoint':dict(before=3,replan=False)},core)
        last = rows[-1]['id']
        while queue.get(last)['status']=='queued':
            if any(queue.get(r['id'])['status'] in ('review','share','checkpoint') for r in rows[:-1]):
                break
            await asyncio.sleep(.1)
        paused = await queue.handle('jobs.open',dict(id=last),core)
        assert paused['status']=='checkpoint' and all(queue.get(r['id'])['status']=='done' for r in rows[:-1])
        await queue.close(None)
        await saved.close(None)
        saved = Sessions(state)
        queue = Jobs(saved.db, agent.extensions, core, lambda:True)
        await queue.start(None)
        assert paused==await queue.handle('jobs.open',dict(id=last),core)
        await queue.handle('jobs.resume',{'id':last,'revision':paused['revision'],'at':0,
            'note':'','class':'public','background':True},core)
        while any(queue.get(r['id'])['status'] in ('queued','running') for r in rows):
            if any(queue.get(r['id'])['status'] in ('review','share','checkpoint') for r in rows):
                break
            await asyncio.sleep(.1)
        reports = [await queue.handle('jobs.open',dict(id=row['id']),core) for row in rows]
        assert all(r['status']=='done' for r in reports),[(r['status'],r['error']) for r in reports]
        archive = next(r for r in reports if r['role']=='Archive')
        event, = archive['events']
        assert event['auto'] and '74623' in event['shared'] and '[1]' in archive['answer']
        assert '74623' in reports[-1]['answer'] and 'bremen' in reports[-1]['answer'].lower()
        paid = (await core('ctl.summary', {}))['usage']
        assert paid['tool']['used']==usage['tool']['used']+1
        assert paid['inference']['used']==usage['inference']['used']+plan['tokens']+sum(r['tokens'] for r in reports)
        print('R27: resumed pinned model synthesis from a reopened checkpoint with one memory charge')
        print('R26: native scoped memory, evidence review and synthesis:',reports[-1]['answer'])
        # Feed two synthetic public page extracts into the same local comparison and evidence gate.
        from research import compare
        sources = [dict(id=i,url=f'https://source{i}.example/news',title='Atlas',
                        excerpt=f'Atlas opens on {day}.',clipped=False,at=1)
                   for i,day in enumerate(('Monday','Friday'),1)]
        progress = dict(sources=sources,tokens=0,stage='compare')
        settings = dict(tier='t2',destination=dest,max_output=256,
                        goal='When does Atlas open? Report the conflicting days in one finding. Quote both complete sentences.')
        if await compare(core,settings,progress)=='queued':
            assert progress['stage']=='repair'
            await compare(core,settings,progress)
        finding, = progress['findings']
        assert finding['kind']=='conflict' and all(s['excerpt'] in progress['answer'] for s in sources)
        assert all(day in finding['text'].casefold() for day in ('monday','friday')),finding['text']
        final_usage = (await core('ctl.summary', {}))['usage']
        assert final_usage['inference']['used']==paid['inference']['used']+progress['tokens']
        assert final_usage['tool']==paid['tool']
        print('R28: local model identified conflicting dates with two matched quotes')
        from assistant import catalog, propose
        await core('ctl.register',dict(host='web'))
        await core('ctl.note.add',dict(host='web',text='Beacon opens in Lisbon.',public=True))
        request = {'class':'public','tier':'t2','destination':dest,
                   'text':'Look up the public note about Beacon in memory. Which city is mentioned? '
                          'Use the exact query Beacon and cite the note as [1].'}
        selection = dict(id=None,revision=0,context=False)
        context = await catalog(queue,core,request,selection)
        picked, = await core('panel.batch',dict(calls=[dict(request,max_output=256,tools=context['schemas'])]))
        assert picked['proposal']==dict(name='memory',arguments=dict(query='Beacon')),picked
        response = await propose(queue,saved,agent.extensions,core,'chat',context,picked['proposal'],
                                 picked['tokens'],autonomous=True)
        assert set(response)=={'started'}
        queued = response['started']
        for job in queued['ids']:
            while queue.get(job)['status'] in ('queued','running'):
                await asyncio.sleep(.1)
            row=await queue.handle('jobs.open',dict(id=job),core)
            assert row['status']=='done',(row['status'],row['error'])
            if job==queued['ids'][0]:
                event,=row['events']
                assert event['auto'] and json.loads(event['arguments'])=={'query':'Beacon'}
                assert event['shared']==event['result'] and 'Lisbon' in event['shared']
        chat=saved.handle('session.open',dict(id=queued['session']['id']))
        turn,=chat['turns']
        assert 'lisbon' in turn['reply'].lower() and 'jobs' not in turn,turn
        usage=(await core('ctl.summary',{}))['usage']
        assert usage['tool']['used']==final_usage['tool']['used']+1
        assert usage['inference']['used']==final_usage['inference']['used']+turn['tokens']
        print('R29: local model selected memory from chat and delivered the saved answer automatically:',turn['reply'])
        # Exercise the worker without an exact grant. The model must construct its own query.
        config = await core('provider',{})
        queue.autonomy.save(dict(mode='independent',revision=0,specialists=False,replan=True,reads=[],
                                  current=queue.autonomy.describe(config)['current'],limit=1),config,queue)
        plan = dict(name='delegate',arguments=dict(plan='Find the city in the public note about Beacon.',tools=['memory']))
        launched = await propose(queue,saved,agent.extensions,core,'chat',context,plan,0,autonomous=True)
        work, join = launched['started']['ids']
        for key in (work, join):
            while queue.get(key)['status'] in ('queued','running'):
                await asyncio.sleep(.1)
            row=await queue.handle('jobs.open',dict(id=key),core)
            assert row['status']=='done',(row['status'],row['error'])
            if key==work:
                event,=row['events']
                assert not row['grants'] and event['auto'] and 'Lisbon' in event['shared']
        chat=saved.handle('session.open',dict(id=launched['started']['session']['id']))
        turn,=chat['turns']
        assert 'lisbon' in turn['reply'].lower() and 'jobs' not in turn
        paid=(await core('ctl.summary',{}))['usage']
        assert paid['tool']['used']==usage['tool']['used']+1
        assert paid['inference']['used']==usage['inference']['used']+turn['tokens']
        print('R32: local worker chose a public query under a one-call limit; saved result:',turn['reply'])
        # No tool name in the question, no scripted proposal and no external search.
        import cloud_chat,focus
        with saved.db:
            focus.store(saved.db,dict(focus.get(saved.db),endpoint='https://index.example/search'))
        probe=Agent(agent.extensions)
        public=dict(task,goal='Какая сейчас погода в Москве? Нужны свежие данные из интернета.',
                    selected=cloud_chat.public_tools(saved.db),grants=[])
        await probe.prepare(core,'hosted',public)
        probe.call['text']=public['goal']
        probe.save_turn=lambda *_:None
        choice=probe.launch(core)
        await probe.worker
        # Agent.run settles cancellation; let the enclosing fixture report its deadline.
        if asyncio.current_task().cancelling():raise asyncio.CancelledError
        assert choice['status']=='review',choice
        event,=choice['events']
        query=json.loads(event['arguments'])['query']
        assert event['name']=='web_search' and 'моск' in query.casefold() and not event['auto'] and not event.get('check'),event
        assert (await core('ctl.summary',{}))['usage']['tool']==paid['tool']
        print('R51 hosted model: selected web_search from memory, tasks and web_search; no dispatch:',query)
        probe.forget()
        # Real native choice and synthesis, but never dispatch to an external site.
        from unittest.mock import patch
        goal=('Research the current public admission rules for the Nivora fellowship online. '
              'State the evidence you need in the optional check field. Which profession is eligible? '
              'Use only the reviewed excerpt and cite it as [1].')
        probe=Agent(agent.extensions)
        await probe.prepare(core,'hosted',dict(public,goal=goal))
        probe.call['text']=goal
        probe.save_turn=lambda *_:None
        before=(await core('ctl.summary',{}))['usage']
        choice=probe.launch(core);await probe.worker
        if asyncio.current_task().cancelling():raise asyncio.CancelledError
        assert choice['status']=='review',choice
        event,=choice['events']
        query=json.loads(event['arguments'])['query']
        assert event['name']=='web_search' and 'nivora' in query.lower() and event.get('check'),event
        url='https://rules.example/admission'
        excerpt='Nivora fellowship: only astronomers can apply.'
        hits=json.dumps(dict(results=[dict(url=url,title='Nivora fellowship eligibility rules')]))
        with patch('research.post',return_value=hits),patch('research.document',return_value=(url,'text/plain',excerpt)):
            await probe.handle(core,'hosted','agent.approve',dict(id=choice['id'],ticket=choice['ticket']))
            await probe.worker
        assert choice['status']=='share' and event['result']==excerpt,choice
        await probe.handle(core,'hosted','agent.share',dict(id=choice['id'],ticket=choice['ticket'],
                           text=excerpt,**{'class':'public'}))
        await probe.worker
        if asyncio.current_task().cancelling():raise asyncio.CancelledError
        assert choice['status']=='done' and 'astronom' in choice['answer'].lower() and '[1] '+url in choice['answer'],choice
        after=(await core('ctl.summary',{}))['usage']
        assert after['tool']['used']==before['tool']['used']+2
        assert after['inference']['used']==before['inference']['used']+choice['tokens']
        print('Investigation hosted: native plan, reviewed synthetic page, cited answer:',event['check'],choice['answer'])
        probe.forget()
    finally:
        await queue.close(None)
        await saved.close(None)


assert os.environ.get('RUNNER_ENVIRONMENT')=='github-hosted'
with tempfile.TemporaryDirectory() as directory:
    # Includes native research and synthesis on shared CPU runners within the 20-minute job.
    asyncio.run(asyncio.wait_for(exercise(Path(directory)), 960))
