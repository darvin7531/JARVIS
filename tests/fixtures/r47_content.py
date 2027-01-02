"""Read-only initiative previews over the real queue, watch and channel tables."""
from pathlib import Path
import sys
import tempfile
import unittest

sys.path.insert(0,str(Path(__file__).resolve().parents[2]/'web'))
import cloud_chat
import telegram_content as content
import telegram_delivery as delivery
from extensions import Extensions
from jobs import Jobs
from sessions import Sessions, notice
from telegram import Telegram


class Content(unittest.IsolatedAsyncioTestCase):
    def setUp(self):
        temp = tempfile.TemporaryDirectory()
        self.addCleanup(temp.cleanup)
        state = Path(temp.name)
        self.sessions = Sessions(state)
        self.db = self.sessions.db
        self.addCleanup(self.db.close)
        self.jobs = Jobs(self.db,Extensions(state,'https://panel.example'),None,lambda:False)
        Telegram(state,self.sessions,self.jobs,None)

    def add(self,topic,reply,now=42,source='https://news.example/'):
        notice(self.db,topic,[dict(text=reply,url=source)],now)
        return delivery.notice_marker(self.db)

    async def test_russian_digest_groups_commits_and_keeps_source_identity(self):
        import initiative,focus,json
        url='https://github.com/acme/atlas/commits/main/'
        news='https://news.example/ai'
        raw=['fix(compaction): keep persisted messages when the context overflows',
             'fix(compaction): handle session_id when the lock is busy',
             'test(compaction): simulate lock contention on isolated hosts']
        rows=[dict(text=t,url=url) for t in raw]+[dict(text='Эксперт рассказал о новых моделях ИИ',url=news)]
        rule=dict(topic='Atlas',initiative=focus.plan(focus.DEFAULT,'Atlas'))
        with self.db:
            self.db.execute("INSERT INTO watches(id,revision,rule,due) VALUES('a',1,?,1)",(json.dumps(rule),))
            self.db.execute("INSERT INTO initiatives(id,until) VALUES('a',?)",(30*initiative.DAY,))
            for hour in (7,9):
                initiative.record(self.db,'a',rule,dict(level='digest',updates=rows),hour*3600)
                initiative.deliver(self.db,9*3600)
        chat,=self.sessions.listing('')
        saved=self.sessions.handle('session.open',dict(id=chat['id']))['turns']
        self.assertEqual(len(saved),2)
        ids=[]
        marker,body=content.notice(self.db,0,True,included=ids)
        self.assertEqual(len(ids),2);self.assertEqual(body.count(url),1);self.assertEqual(body.count(news),1)
        self.assertIn(rows[-1]['text'],body)
        for text in (saved[0]['reply'],body):
            self.assertNotRegex(text,'fix\\(|test\\(|persisted messages|session_id')
            self.assertIn('сжат',text.casefold());self.assertIn('блокиров',text.casefold())
            self.assertIn('тест',text.casefold());self.assertIn('переполн',text.casefold())
        self.assertEqual(saved[0]['original'],'\n\n'.join(raw))
        self.assertEqual(content.notice(self.db,marker,True),(marker,None))
        self.assertNotIn('сжат',content.notice(self.db,0,False)[1])
        print('Russian digest: grouped commits, originals, one link per page, unchanged marker on replay')

    def test_digest_cursor_and_preview_do_not_consume(self):
        old = self.add('Old','previous')
        self.add('Сводка · Orion','Release 2.0\nПроверьте совместимость.')
        self.add('Сводка · Orion','Second',42,'https://news.example/two')
        end = self.add('Сводка · Lyra','Third')
        latest = self.add('Draco','Fourth',43)
        before = self.db.total_changes
        marker,text = content.notice(self.db,old,True)
        self.assertEqual(marker,end)
        self.assertEqual(text.count('Сводка · '),1)
        self.assertEqual(text.count('Orion'),1)
        for value in ('Release 2.0','Проверьте совместимость.','Second','https://news.example/two','Lyra','Third'):
            self.assertIn(value,text)
        self.assertNotRegex(text,'Old|previous|Draco|Fourth')
        self.assertEqual(content.notice(self.db,old,True),(marker,text))
        self.assertIn('Fourth',content.notice(self.db,marker,True)[1])
        self.assertEqual(content.notice(self.db,latest,True),(latest,None))
        self.assertEqual(content.notice(self.db,old,False),
                         (latest,'Новое уведомление в JARVIS. Откройте панель, чтобы посмотреть.'))
        self.assertEqual(before,self.db.total_changes)
        self.db.rollback()
        self.assertEqual(delivery.notice_marker(self.db),0)

    def test_digest_limit_keeps_whole_links_and_next_row(self):
        first = self.add('Orion','Я'*5000,source='https://news.example/first')
        last = self.add('Lyra','Next')
        marker,text = content.notice(self.db,0,True)
        self.assertEqual(marker,first)
        self.assertLessEqual(len(text),3500)
        self.assertIn('ЯЯЯ',text)
        self.assertIn('https://news.example/first',text)
        marker,text = content.notice(self.db,marker,True)
        self.assertEqual(marker,last)
        self.assertIn('Next',text)
        self.assertNotIn('ЯЯЯ',text)

    def test_local_untrusted_and_withdrawn(self):
        marker = 0
        for source in ('local:initiative','local:interests','http://news.example/',
                       'https://user@news.example/','https://news.example/?q=hidden',
                       'https://news.example/'+'x'*3600):
            end = self.add('Private','Do not send',source=source)
            self.assertEqual(content.notice(self.db,marker,True),content.notice(self.db,marker,False))
            self.assertIsNotNone(content.notice(self.db,marker,True)[1])
            marker = end
        self.add('Private','Записка отозвана.',source='local:initiative')
        self.db.execute('UPDATE watch_notices SET unread=0')
        self.assertIsNone(content.notice(self.db,marker,True)[1])
        latest = self.add('Deleted','Gone')
        self.db.execute('DELETE FROM chats')
        self.assertEqual(content.notice(self.db,marker,True),(latest,None))

    def test_only_checked_source_and_separate_local_notification(self):
        first = self.add('Orion','New version https://untrusted.example/?q=hidden\nПроверьте совместимость.')
        local = self.add('Private','Do not share',source='local:initiative')
        end = self.add('Lyra','Later')
        marker,text = content.notice(self.db,0,True)
        self.assertEqual(marker,first)
        self.assertIn('Проверьте совместимость.',text)
        self.assertNotRegex(text,'untrusted|hidden|Private|share|Later')
        self.assertEqual(content.notice(self.db,first,True),(local,'Новое уведомление в JARVIS. Откройте панель, чтобы посмотреть.'))
        self.assertIn('Later',content.notice(self.db,local,True)[1])

    def finish(self,key,answer,**progress):
        self.jobs.finish(self.jobs.get(key),'done',progress=dict(answer=answer,tokens=1,**progress))
        return delivery.task_marker(self.db)

    def enqueue(self,key,**fields):
        task = {'class':'public','goal':'private goal','selected':[],'grants':[],'steps':0,**fields}
        self.jobs.enqueue([(key,task,0,[],None)])

    async def test_only_final_cloud_answer_and_no_replay(self):
        config = dict(configured=True,allow_public=True,blocked=False,has_key=True,kind='openai',
                      base_url='https://cloud.example',models=dict.fromkeys(('t1','t2','t3'),'lab'),max_output=256)
        async def provider(op,data):
            self.assertEqual(op,'provider')
            return config
        policy = self.jobs.autonomy
        saved = policy.save(dict(revision=0,mode='independent',limit=2,reads=[],specialists=True,
                            replan=False,current=policy.describe(config)['current']),config,self.jobs)
        data = dict(text='private prompt',tier='t2',selected=cloud_chat.PUBLIC_TOOLS,background=True,
                    destination=dict(kind='openai',model='lab',base_url=config['base_url']),
                    revision=saved['revision'],session=dict(id=None,revision=0,context=False))
        data['class'] = 'public'
        work = await cloud_chat.enqueue(self.jobs,self.sessions,provider,data)
        for key in work['ids'][:-1]:
            current = self.finish(key,'intermediate')
            for details in (False,True):
                self.assertEqual(content.task(self.db,0,details),(current,None))
        last = self.finish(work['ids'][-1],'Final',stage='join')
        marker,text = content.task(self.db,0,True)
        self.assertEqual(marker,last)
        self.assertIn('Final',text)
        self.assertNotRegex(text,'intermediate|private')
        self.assertEqual(content.task(self.db,marker,True),(marker,None))
        self.assertNotIn('Final',content.task(self.db,0,False)[1])
        self.db.execute('''UPDATE agent_jobs SET progress=json_set(progress,'$.events',
                        json_array(json_object('result','audit'))) WHERE id=?''',(work['ids'][0],))
        self.assertEqual(content.task(self.db,0,True),content.task(self.db,0,False))
        self.db.rollback()
        self.assertEqual(content.task(self.db,0,True),(marker,text))
        policy.save(dict(revision=saved['revision'],mode='review',limit=2,reads=[],specialists=False,
                         replan=False,current=policy.describe(config)['current']),config,self.jobs)
        self.assertIsNone(content.task(self.db,0,True)[1])

    def test_private_and_tool_tasks_are_neutral(self):
        marker = 0
        for key,fields in [('private',{'class':'private'}),('unknown',{'class':None}),
                           ('tool',dict(selected=[dict(builtin='memory')])),('events',{}),('research',dict(research=True))]:
            self.enqueue(key,**fields)
            end = self.finish(key,'internal',events=[dict(result='audit')] if key=='events' else [])
            self.assertEqual(content.task(self.db,marker,True),
                             (end,'Задача выполнена. Результат доступен в панели JARVIS.'))
            marker = end

    def test_task_cursor_excludes_telegram_read_deleted_and_old(self):
        for key in ('old','telegram','read','deleted','first','next'):
            self.enqueue(key)
        old = self.finish('old','old answer')
        self.db.execute("INSERT INTO telegram_jobs VALUES('telegram',7,9)")
        self.finish('telegram','direct reply')
        self.finish('read','seen')
        self.finish('deleted','gone')
        self.db.execute("UPDATE agent_jobs SET unread=0 WHERE id='read'")
        self.db.execute("DELETE FROM agent_jobs WHERE id='deleted'")
        for details in (False,True):
            self.assertEqual(content.task(self.db,old,details),(delivery.task_marker(self.db),None))
        first = self.finish('first','Answer '+'Я'*5000)
        latest = self.finish('next','Next')
        self.db.execute('BEGIN')
        marker,text = content.task(self.db,old,True)
        self.assertEqual(marker,first)
        self.assertIn('Answer',text)
        self.assertLessEqual(len(text),3500)
        self.assertNotRegex(text,'private|Next|old answer|direct reply')
        self.assertIn('Next',content.task(self.db,marker,True)[1])
        self.assertEqual(content.task(self.db,old,False),
                         (latest,'Задача выполнена. Результат доступен в панели JARVIS.'))
        self.assertTrue(self.db.in_transaction)


if __name__=='__main__':
    unittest.main()
