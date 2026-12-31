"""Exercise the paid JOIN through the queue, including persisted answers and usage."""
import json
from pathlib import Path
import sys
import tempfile
import unittest

sys.path.insert(0,str(Path(__file__).resolve().parents[2]/'web'))
from extensions import Extensions
from jobs import Jobs
from plans import advance
from research import report
from sessions import Sessions


LOOKUP = dict(answer='Открытие в мае [1].',events=[
    dict(name='memory',shared='excerpt-only',result='private-result'),
    dict(name='memory',shared='unused'),
    dict(name='memory',shared='failed',error='tool_reported_error')])


class Join(unittest.IsolatedAsyncioTestCase):
    async def join(self, reply, **parents):
        calls = []
        async def core(op, data):
            self.assertEqual(op,'panel.batch')
            calls.extend(data['calls'])
            return [dict(text=reply,tokens=23)]

        with tempfile.TemporaryDirectory() as temp:
            state = Path(temp)
            db = Sessions(state).db
            try:
                jobs = Jobs(db,Extensions(state,'http://127.0.0.1'),core,lambda:True)
                task = dict(goal='Когда открытие?',tier='t2',destination=dict(kind='local'),max_output=256)
                assignment = (dict(id='coordinator',role='Координатор',plan=True),
                              dict(stage='join',task='Итоговый ответ'))
                entries = [(role,dict(task,role=role),0,[],None) for role in parents]
                jobs.enqueue(entries+[('final',task,0,list(parents),assignment)])
                for role, result in parents.items():
                    jobs.finish(jobs.get(role),'done',progress=dict(result,tokens=10))
                jobs.claim_wave([jobs.get('final')])
                await jobs.worker
                final = jobs.get('final')
                self.assertEqual((final['status'],final['tokens']),('done',23))
                answer = json.loads(final['progress'])['answer']
            finally:
                db.close()
        call, = calls
        self.assertTrue(call['text'].startswith('JOIN:'))
        for private in ('excerpt-only','private-result'):
            self.assertNotIn(private,call['text']+answer)
        return answer

    async def test_unconfirmed_or_missing_reference(self):
        for reply in ('Итог [9]', 'Итог', 'Итог [1][2]', 'Итог [3]'):
            with self.subTest(reply=reply):
                answer = await self.join(reply,Архив=LOOKUP,Редактор=dict(answer='Ошибка [9]'),
                                         Город=dict(answer='Бремен'))
                self.assertNotIn('Итог',answer)
                self.assertNotIn('[9]',answer)
                self.assertIn(LOOKUP['answer'],answer)
                self.assertIn('Бремен',answer)

    async def test_partial_and_fabricated_refs(self):
        another = dict(answer='Две даты [1] [2].',events=LOOKUP['events'])
        self.assertIn(another['answer'],await self.join('Первая [1]',Архив=another))
        self.assertEqual(await self.join('Итог [7]',Автор=dict(answer='Текст')),'Автор: Текст')

    async def test_branch_local_numbers(self):
        calendar = dict(answer='Закрытие в июне [1].',events=[dict(name='file_read',shared='June')])
        answer = await self.join('Оба события в мае [1].',Архив=LOOKUP,Календарь=calendar)
        self.assertNotIn('Оба события',answer)
        self.assertIn('Архив: '+LOOKUP['answer'],answer)
        self.assertIn('Календарь: '+calendar['answer'],answer)

    async def test_join_cannot_swap_evidence_after_recheck(self):
        checked = 'Открытие в мае [1]. Закрытие в июне [2].'
        swapped = 'Закрытие в июне [1]. Открытие в мае [2].'
        worker = dict(stage='revise',draft=swapped,events=[
            dict(name='memory',shared='Открытие в мае.'),
            dict(name='file_read',shared='Закрытие в июне.')])
        self.assertEqual(advance(worker,dict(text=checked)),'queued')
        self.assertEqual(advance(worker,dict(text='{"accept":true,"feedback":""}')),'done')
        reviewer = dict(answer=swapped)
        for parents in (dict(Архив=worker,Редактор=reviewer),dict(Редактор=reviewer,Архив=worker)):
            with self.subTest(order=list(parents)):
                answer = await self.join(swapped,**parents)
                self.assertIn(checked,answer)
                self.assertNotIn(swapped,answer)

    async def test_research_uses_verified_refs_not_numbers_in_quotes(self):
        sources = {i:dict(id=i,url=f'https://news.example/{i}',excerpt=quote) for i,quote in
                   [(1,'Май [9].'),(3,'В июне.')]}
        refs = [dict(id=i,quote=s['excerpt']) for i,s in sources.items()]
        finding = dict(kind='conflict',text='Май или июнь.',refs=refs)
        findings, answer = report(json.dumps(dict(findings=[finding])),sources)
        pages = dict(answer=answer,findings=findings,sources=list(sources.values()))
        self.assertEqual(await self.join('Май [1] или июнь [3]',Источники=pages),'Май [1] или июнь [3]')
        result = await self.join('Выдумка [9]',Источники=pages)
        self.assertNotIn('Выдумка',result)
        self.assertIn('Май или июнь.',result)
        self.assertIn('[3]',result)

    async def test_valid_join_and_plain_text(self):
        reply = 'В мае [1].'
        self.assertEqual(await self.join(reply,Архив=LOOKUP,Рецензент=dict(answer=reply)),reply)
        self.assertEqual(await self.join('  Итог  ',Автор=dict(answer='Текст')),'Итог')


if __name__=='__main__':
    unittest.main(verbosity=2)
