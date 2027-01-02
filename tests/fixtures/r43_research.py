"""R43: check real watch projections and quote selection without network access."""
import json
from pathlib import Path
import sys
import unittest
from unittest.mock import patch

sys.path.insert(0,str(Path(__file__).resolve().parents[2]/'web'))
import watch
import watch_research as study


class Research(unittest.IsolatedAsyncioTestCase):
    async def test_no_hits_from_failed_engines_is_not_a_quiet_baseline(self):
        data={'query':'Atlas','endpoint':'https://news.example/search','class':'public'}
        failed=[['example','timeout']]
        async def search(hits,errors):
            raw=json.dumps(dict(results=hits,unresponsive_engines=errors)).encode()
            with patch('research.post',return_value=raw):
                return await watch.research.search(self.core,data)
        with self.assertRaisesRegex(ValueError,'search_failed'):
            await search([],failed)
        self.assertEqual(await search([],[]),[])
        hit=dict(title='Atlas',url='https://news.example/post')
        self.assertEqual(await search([hit],failed),[hit])

    def setUp(self):
        self.provider = dict(configured=True,allow_public=True,blocked=False,has_key=True,kind='openai',
                             base_url='https://cloud.example',models=dict(t1='small'),max_output=512)
        grant = dict(current=study.destination(self.provider),tier='t1',public=True)
        self.plan = dict(goal='Atlas ?id=hidden',analysis=grant,verify='',select_one=True)
        self.calls = []
        self.level = 'note'
        self.quote = None

    async def core(self,op,data):
        if op=='provider':
            return self.provider
        if op in ('panel.online','panel.charge'):
            return True
        self.assertEqual(op,'panel.batch')
        call, = data['calls']
        context = json.loads(call['text'].split('\n',1)[1])
        self.calls.append(context)
        quote = self.quote or context['updates'][-1]
        return [dict(text=json.dumps(dict(level=self.level,quote=quote,advice='wait')))]

    async def check_page(self,update,page):
        plan = dict(self.plan,verify='https://docs.example/notes')
        with patch.object(study,'document',return_value=(plan['verify'],'text/plain',page)):
            return await study.investigate(self.core,plan,[update],watch.lines,lambda:None)

    def test_links_and_clipped_tokens(self):
        for token in ('../hidden','docs/hidden',r'files\hidden','#hidden','?hidden','key=hidden',
                      'hidden.example','https://hidden','…hidden','hidden…','%2Fhidden','hidden@example.org',
                      'Bearer hidden','token: hidden','Authorization: Bearer hidden'):
            with self.subTest(token=token):
                self.assertEqual(study.public_text(f'Atlas {token} 3.2'),'Atlas 3.2')
        title = 'https://example.org/hidden Atlas 3.2 hidden.example release'
        self.assertEqual(study.cloud_sample(title,title.index('hidden'),title.index('.example')),'Atlas 3.2')
        title = 'Bearer hidden Atlas'
        self.assertEqual(study.cloud_sample(title,title.index('hidden'),len(title)),'Atlas')

    async def test_search_does_not_expose_a_clipped_hostname(self):
        query = {'class':'public','endpoint':'https://news.example/search','query':'Atlas'}
        title = 'Atlas '+('x '*84)+'hidden.example'
        hit = dict(title=title,url='https://news.example/page')
        with patch.object(watch.research,'post',return_value=json.dumps(dict(results=[hit]))):
            row, = await watch.research.search(self.core,query)
        self.assertEqual(study.public_text(row['title']),'Atlas '+('x '*84).strip())

    async def test_watch_cuts_through_url(self):
        rule = dict(terms=['Atlas'],query='',initiative=self.plan)
        title = 'https://news.example/'+('x'*200)+'hidden Atlas 3.2'
        _,updates = watch.changes(rule,[],[(title,'https://news.example')])
        self.assertEqual(updates[0]['public_text'],'Atlas 3.2')
        result = await study.investigate(self.core,self.plan,updates,watch.lines,lambda:None)
        self.assertEqual(self.calls,[dict(goal='Atlas',updates=['Atlas 3.2'])])
        self.assertNotIn('public_text',result['updates'][0])

    async def test_only_safe_fields_leave_the_server(self):
        update = dict(text='hidden Atlas 3.2 hidden',public_text='Atlas 3.2',url='https://hidden.example')
        excerpt = 'Atlas 3.2 '+'x'*340
        result = await self.check_page(update,excerpt+' hidden.example/path')
        self.assertEqual(self.calls,[dict(goal='Atlas',updates=['Atlas 3.2'],excerpt=excerpt)])
        item, = result['updates']
        self.assertEqual(set(item),{'text','url'})
        self.assertTrue(item['text'].startswith(update['text']+'\n'))
        self.assertIn(excerpt,item['text'])
        self.assertEqual(item['url'],update['url'])

    async def test_idna_hostnames_stay_out_of_both_clipped_sources(self):
        rule = dict(terms=['Atlas'],query='',initiative=self.plan)
        title = 'https://news.example/'+('x'*200)+' hidden。example Atlas 3.2'
        _,updates = watch.changes(rule,[],[(title,'https://news.example')])
        excerpt = 'Atlas 3.2 опубликован'
        page = excerpt+' docs．example mirror｡example https://docs.example/'+('x'*360)
        result = await self.check_page(updates[0],page)
        self.assertEqual(self.calls,[dict(goal='Atlas',updates=['Atlas 3.2'],excerpt=excerpt)])
        self.assertEqual(result['level'],'note')

    async def test_no_corroboration_from_incidental_overlap(self):
        update = dict(text='Atlas 3.2 опубликован в 2026 году',url='https://news.example')
        for page in ('Отчёт опубликован в 2026 году','Atlas архив','Beta 3.2 опубликован',
                     'Atlas 3.1 опубликован в 2026 году','Atlas /hidden 3.2 опубликован'):
            with self.subTest(page=page):
                result = await self.check_page(update,page)
                self.assertEqual(result,dict(level=None,updates=[update],error='verify_failed'))
        update['text'] = 'Atlas опубликован в 2026 году'
        result = await self.check_page(update,'Atlas опубликован в 2026 году')
        self.assertEqual(result['error'],'verify_failed')
        self.assertEqual(self.calls,[])

    async def test_search_hit_cannot_corroborate_itself(self):
        update = dict(text='Atlas 3.2',url='https://docs.example/notes')
        result = await self.check_page(update,'Atlas 3.2 опубликован')
        self.assertEqual(result,dict(level=None,updates=[update],error='verify_failed'))
        self.assertEqual(self.calls,[])

        # A second hit with the same headline is still an independent source.
        other = dict(update,url='https://news.example/3.2')
        plan = dict(self.plan,verify=update['url'])
        with patch.object(study,'document',return_value=(plan['verify'],'text/plain',update['text'])):
            result = await study.investigate(self.core,plan,[update,other],watch.lines,lambda:None)
        chosen, = result['updates']
        self.assertEqual(chosen['url'],other['url'])
        self.assertIn(plan['verify'],chosen['text'])

    async def test_shared_dependency_version_is_not_the_release(self):
        for title,page in (('Atlas 3.3 требует Beta 3.2','Atlas 3.2 опубликован'),
                           ('Atlas 3.2 опубликован','Atlas 3.3 требует Beta 3.2')):
            with self.subTest(title=title):
                update = dict(text=title,url='https://news.example/release')
                result = await self.check_page(update,page)
                self.assertEqual(result,dict(level=None,updates=[update],error='verify_failed'))
        self.assertEqual(self.calls,[])

    async def test_named_change_without_version(self):
        update = dict(text='Atlas меняет лицензию',url='https://news.example')
        result = await self.check_page(update,'Atlas меняет лицензию в январе')
        self.assertEqual(result['level'],'note')

    async def test_no_fallback_to_private_or_unidentifiable_text(self):
        item = dict(text='Atlas hidden',url='https://news.example')
        for value in ('','/hidden','…','опубликован 2026'):
            result = await study.investigate(self.core,self.plan,[dict(item,public_text=value)],watch.lines,lambda:None)
            self.assertEqual(result,dict(level=None,updates=[item],error='analysis_failed'))
        self.assertEqual(self.calls,[])

    async def test_russian_translation_in_existing_assessment_is_bound_to_the_quote(self):
        import telegram_content as content,initiative,focus,tempfile
        from sessions import Sessions
        from jobs import Jobs
        from extensions import Extensions
        title='Atlas 3.2 reduces memory use when opening large projects'
        translated='В Atlas 3.2 снизили расход памяти при открытии больших проектов.'
        item=dict(text=title,url='https://news.example/atlas')
        calls=[]
        async def core(op,data):
            if op!='panel.batch':return await self.core(op,data)
            call,=data['calls'];calls.append(call)
            result=dict(level='digest',quote=title,advice='compare',ru=translation)
            return [dict(text=json.dumps(result))]
        for translation in (translated,'Переходите по ссылке https://other.example',
                            'Установите обновление 9.9 немедленно','Not a translation'):
            result=await study.investigate(core,self.plan,[item.copy()],watch.lines,lambda:None)
            self.assertEqual(result['level'],'digest')
            update,=result['updates']
            self.assertTrue(update['text'].startswith(title))
            if translation!=translated:
                self.assertNotIn(translation,str(update));continue
            self.assertEqual(len(calls),1);self.assertNotIn('tools',calls[0])
            self.assertIn('Russian',calls[0]['text'])
            self.assertEqual(json.loads(calls[0]['text'].split('\n',1)[1]),dict(goal='Atlas',updates=[title]))
            with tempfile.TemporaryDirectory() as state:
                sessions=Sessions(Path(state));db=sessions.db
                Jobs(db,Extensions(Path(state),'https://panel.example'),None,lambda:False)
                content.delivery.init(db)
                rule=dict(topic='Atlas',initiative=focus.plan(focus.DEFAULT,'Atlas'))
                with db:
                    db.execute("INSERT INTO watches(id,revision,rule,due) VALUES('r',1,?,1)",(json.dumps(rule),))
                    db.execute("INSERT INTO initiatives(id,until) VALUES('r',?)",(30*initiative.DAY,))
                    initiative.record(db,'r',rule,result,7*3600)
                db.close();sessions=Sessions(Path(state));db=sessions.db
                with db:initiative.deliver(db,9*3600)
                body=content.notice(db,0,True)[1]
                self.assertIn(translated,body);self.assertNotIn(title,body);self.assertIn(item['url'],body)
                db.close()

    async def test_analysis_limit_falls_back_to_local_fields(self):
        def limit():
            raise ValueError('analysis_limit')
        items = [dict(text='Atlas 3.2 /hidden',url='https://news.example',public_text='Atlas 3.2')]
        with self.assertRaisesRegex(ValueError,'analysis_limit'):
            await study.investigate(self.core,self.plan,items,watch.lines,limit)
        self.assertNotIn('public_text',items[0])
        self.assertEqual(self.calls,[])

    async def test_ambiguous_second_page_stays_local(self):
        items = [dict(text='Atlas 3.2',url='https://news.example/'+i) for i in ('1','2')]
        plan = dict(self.plan,verify='https://docs.example/notes')
        with patch.object(study,'document',return_value=(plan['verify'],'text/plain','Atlas 3.2')):
            result = await study.investigate(self.core,plan,items,watch.lines,lambda:None)
        self.assertEqual(result,dict(level=None,updates=items,error='verify_failed'))
        self.assertEqual(self.calls,[])

    async def test_quote_identifies_exact_source_after_redaction(self):
        items = [dict(text='Atlas 3.2 /hidden'+i,url='https://news.example/'+i) for i in ('1','2')]
        result = await study.investigate(self.core,self.plan,items,watch.lines,lambda:None)
        first,second = self.calls[0]['updates']
        self.assertNotEqual(first,second)
        self.assertNotIn('hidden',str(self.calls))
        chosen, = result['updates']
        self.assertEqual(chosen,dict(items[1],text=items[1]['text']+'\n'+study.ADVICE['wait']))
        self.quote = 'Atlas 3.2'
        result = await study.investigate(self.core,self.plan,items,watch.lines,lambda:None)
        self.assertEqual(result,dict(level=None,updates=items,error='analysis_failed'))

    async def test_denial_is_not_corroboration(self):
        update = dict(text='Atlas 3.2 опубликован',url='https://news.example/3.2')
        for page in ('Atlas 3.2 не опубликован','Atlas 3.2 has not been released',
                     'Atlas 3.2 опубликован. Релиз Atlas 3.2 отменён'):
            with self.subTest(page=page):
                result = await self.check_page(update,page)
                self.assertEqual(result,dict(level=None,updates=[update],error='verify_failed'))
        denied = dict(update,text='Atlas 3.2 не опубликован')
        result = await self.check_page(denied,update['text'])
        self.assertEqual(result,dict(level=None,updates=[denied],error='verify_failed'))
        self.assertEqual(self.calls,[])

    async def test_manual_corroboration_keeps_other_sources(self):
        first,second = items = [dict(text='Atlas '+v,url='https://news.example/'+v) for v in ('3.2','3.3')]
        plan = dict(self.plan,verify='https://docs.example/notes',select_one=False)
        excerpt = 'Atlas 3.3 опубликован'
        page = 'Atlas 3.2 не опубликован\n'+excerpt

        async def investigate():
            with patch.object(study,'document',return_value=(plan['verify'],'text/plain',page)) as read:
                result = await study.investigate(self.core,plan,items,watch.lines,lambda:None)
            read.assert_awaited_once()
            return result

        result = await investigate()
        self.assertEqual(self.calls,[dict(goal='Atlas',updates=['Atlas 3.3'],excerpt=excerpt)])
        text = f"Atlas 3.3\nДля сверки: «{excerpt}»\n{plan['verify']}\n{study.ADVICE['wait']}"
        self.assertEqual(result,dict(level='note',updates=[first,dict(second,text=text)]))

        self.quote = first['text']
        self.assertEqual(await investigate(),dict(level=None,updates=items,error='analysis_failed'))

        self.quote,self.level = None,'skip'
        self.assertEqual(await investigate(),dict(level=None,updates=[first]))

    async def test_corroboration_cannot_be_reassigned_to_a_different_update(self):
        items = [dict(text='Atlas '+version,url='https://news.example/'+version) for version in ('3.2','3.3')]
        plan = dict(self.plan,verify='https://docs.example/notes')
        with patch.object(study,'document',return_value=(plan['verify'],'text/plain','Atlas 3.2')):
            result = await study.investigate(self.core,plan,items,watch.lines,lambda:None)
        self.assertEqual(self.calls,[dict(goal='Atlas',updates=['Atlas 3.2'],excerpt='Atlas 3.2')])
        self.assertEqual(result['updates'][0]['url'],items[0]['url'])
        self.assertIn('Для сверки',result['updates'][0]['text'])

if __name__=='__main__':
    unittest.main(verbosity=2)
