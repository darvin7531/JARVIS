"""Owner statements are local evidence, never a transcript or a prompt."""
from datetime import date
from pathlib import Path
import sys
import unittest

sys.path.insert(0,str(Path(__file__).resolve().parents[2]/'web'))
from context_language import facts, parse, words


class Language(unittest.TestCase):
    def test_recall_does_not_create_new_evidence(self):
        for request in ('Мои цели','Напомни мои предпочтения','Какие у меня проекты',
                        'Какие у меня цели?','Какой следующий шаг по Atlas?','На чём остановились в Atlas?',
                        'What are my goals?','What’s next for Atlas?',
                        'What are my preferences','What are my projects','Where did we leave off'):
            with self.subTest(request=request):
                self.assertIsNone(parse(request))
                self.assertEqual(list(facts(request)),[])

    def test_project_and_shared_tool_are_distinct(self):
        prefer = 'Для проекта Atlas предпочитаю Python'
        goal = 'Моя цель — перенести Boreal на SQLite'
        self.assertEqual(list(facts(f'{prefer}. {goal}.')),[
            (prefer,('prefer','Atlas',{'atlas':'Atlas','python':'Python'},None)),
            (goal,('goal','Boreal',{'перенести':'перенести','boreal':'Boreal','sqlite':'SQLite'},None)),
        ])
        self.assertEqual(parse('Моя цель — перенести Atlas на SQLite')[:2],('goal','Atlas'))
        self.assertEqual(parse('В проекте Boreal уже настроил SQLite'),
                         ('done','Boreal',{'boreal':'Boreal','sqlite':'SQLite'},None))

    def test_project_name_outweighs_the_first_tool(self):
        for project,key in (('Space Station 14','space station 14'),('SS14','space station 14'),
                            ('Unreal Engine','unreal engine'),('UE5','unreal engine')):
            terms = {key:project,'c++':'C++'}
            for phrase,kind in ((f'Для проекта {project} предпочитаю C++','prefer'),
                                (f'Моя цель — настроить C++ в проекте {project}','goal')):
                with self.subTest(phrase=phrase):
                    expected = (kind,project,terms,None)
                    self.assertEqual(parse(phrase),expected)
                    self.assertEqual(list(facts(phrase)),[(phrase,expected)])
        self.assertEqual(parse('I need SQLite in project C++'),
                         ('goal','C++',{'sqlite':'SQLite','c++':'C++'},None))

    def test_shared_prefix_and_task_do_not_merge_projects(self):
        north = 'Нужно подготовить экспорт CSV в проекте Atlas North'
        south = 'Нужно подготовить экспорт CSV в проекте Atlas South'
        closed = 'Проект Atlas North завершён'
        task = {'подготовить':'подготовить','экспорт':'экспорт','csv':'CSV'}
        self.assertEqual(list(facts(f'{north}. {south}. {closed}.')),[
            (north,('goal','Atlas North',{'atlas north':'Atlas North',**task},None)),
            (south,('goal','Atlas South',{'atlas south':'Atlas South',**task},None)),
            (closed,('close','Atlas North',{'atlas north':'Atlas North'},None)),
        ])

    def test_compound_project_prefix_still_requires_owner_evidence(self):
        self.assertEqual(parse('In project Atlas South I use Unreal Engine 5'),
                         ('work','Atlas South',{'atlas south':'Atlas South','unreal engine':'Unreal Engine 5'},None))
        self.assertIsNone(parse('В проекте Atlas North коллега настроил C++'))
        self.assertIsNone(parse('Нужно подготовить экспорт в проекте Atlas North и в проекте Atlas South'))

    def test_single_statement_compatibility(self):
        for text,kind,topic in (
            ('Для Atlas предпочитаю резервные копии','prefer','Atlas'),
            ('Больше не предпочитаю Godot','unprefer','Godot'),
            ('Не следи за Atlas','veto','atlas'),
            ('Как сделать освещение в Godot?','ask','Godot'),
            ('Предпочитаю Godot для прототипов','prefer','Godot'),
            ('Не могу настроить тени в Godot','blocked','Godot'),
            ('Разрабатываю игру на Godot','work','Godot'),
            ('Не могу включить Vulkan в проекте Boreal на Godot после обновления версии','blocked','Boreal'),
            ('Открытый вопрос: как перенести шейдеры в Godot?','ask','Godot'),
            ('Вернусь к Atlas, когда появится поддержка Vulkan','wait','Atlas'),
            ('Отложил проект Atlas: экспорт таблицы в CSV','wait','Atlas'),
            ('В проекте Boreal уже настроил SQLite','done','Boreal'),
            ('Проект Atlas завершён','close','Atlas'),
            ('I prefer C++','prefer','C++'),
        ):
            with self.subTest(text=text):
                result = parse(text)
                self.assertEqual(result[:2],(kind,topic))
                self.assertEqual(list(facts(text)),[(text,result)])
        self.assertEqual(words('Godot Engine и SS14'),{'godot':'Godot Engine','space station 14':'SS14'})

    def test_dates_stay_with_their_statement(self):
        first = 'Нужно подготовить показ проекта Atlas к 2030-04-15'
        second = 'Перенёс срок проекта Atlas с 2030-04-15 на 2030-04-19'
        result = [(phrase,kind,day) for phrase,(kind,_,_,day) in facts(first+'. '+second)]
        self.assertEqual(result,[(first,'goal',(date(2030,4,15)-date(1970,1,1)).days),
                                 (second,'reschedule',(date(2030,4,19)-date(1970,1,1)).days)])
        self.assertIsNone(parse('Отложил Atlas до 2030-02-31'))
        self.assertIsNone(parse('Перенёс срок проекта Atlas с 2030-02-31 на 2030-04-19'))
        self.assertEqual(parse('I rescheduled the deadline for project Atlas from 2030-04-15 to 2030-04-19'),
                         parse(second))
        self.assertEqual(parse('I rescheduled project Atlas to 2030-04-19'),parse(second))
        self.assertIsNone(parse('I need to export CSV in project Atlas by 2030-04-15 or 2030-04-19'))

    def test_english_decisions_and_task_completion(self):
        text = ('For project Atlas, I now prefer SQLite. In project Boreal I use Rust instead of Python. '
                'My goal is to export CSV in project Atlas by 2030-04-15. '
                'I need to import JSON in project Atlas tomorrow. I completed the CSV export in project Atlas.')
        self.assertEqual([fact for _,fact in facts(text)],[
            ('prefer','Atlas',{'atlas':'Atlas','sqlite':'SQLite'},None),
            ('work','Boreal',{'boreal':'Boreal','rust':'Rust'},None),
            ('goal','Atlas',{'atlas':'Atlas','csv':'CSV','export':'export'},(date(2030,4,15)-date(1970,1,1)).days),
            ('goal','Atlas',{'atlas':'Atlas','json':'JSON','import':'import'},None),
            ('close','Atlas',{'atlas':'Atlas','csv':'CSV','export':'export'},None),
        ])
        self.assertEqual(parse('I no longer prefer SQLite for project Atlas')[:2],('unprefer','Atlas'))

    def test_independent_project_evidence_in_source_order(self):
        prefer = 'Теперь для проекта Atlas предпочитаю PostgreSQL'
        work = 'Вместо Python в проекте Atlas теперь использую Rust'
        goal = 'Моя цель в проекте Atlas — подготовить экспорт CSV'
        done = 'Завершил экспорт CSV в проекте Atlas'
        text = f'{prefer}. {work}; {goal}\n{done}.'
        self.assertIsNone(parse(text))
        result = list(facts(text))
        self.assertEqual([phrase for phrase,_ in result],[prefer,work,goal,done])
        self.assertEqual([fact[:2] for _,fact in result],
                         [('prefer','Atlas'),('work','Atlas'),('goal','Atlas'),('close','Atlas')])
        self.assertEqual(result[0][1][2],{'atlas':'Atlas','postgresql':'PostgreSQL'})
        self.assertEqual(result[1][1][2],{'atlas':'Atlas','rust':'Rust'})
        self.assertEqual(set(result[2][1][2]).intersection(result[3][1][2]),{'atlas','экспорт','csv'})
        for phrase,fact in result:
            self.assertEqual(parse(phrase),fact)

    def test_ignore_unrelated_requests_and_negations(self):
        text = 'Предпочитаю SQLite. Помоги мне настроить Atlas! Не завершил проект Vega. Меня интересует Godot.'
        self.assertEqual([(t,r[1]) for t,r in facts(text)],
                         [('Предпочитаю SQLite','SQLite'),('Меня интересует Godot','Godot')])

    def test_project_labels_do_not_cross_statement_boundaries(self):
        text = 'Для проекта Atlas предпочитаю SQLite. Пароль: Лимон. В проекте Vega использую Rust.'
        self.assertEqual(list(facts(text)),[
            ('Для проекта Atlas предпочитаю SQLite',('prefer','Atlas',{'atlas':'Atlas','sqlite':'SQLite'},None)),
            ('В проекте Vega использую Rust',('work','Vega',{'vega':'Vega','rust':'Rust'},None)),
        ])

    def test_reject_ambiguous_or_sensitive_evidence(self):
        for text in (
            'Не завершил экспорт CSV в проекте Atlas', 'Экспорт в проекте Atlas не завершён',
            'Не использую Python в проекте Atlas', 'Если закончу отчёт, предпочитаю Rust',
            'В проекте Atlas использую Rust, если хватит времени', 'Возможно, предпочитаю SQLite',
            'Предпочитаю Rust или Python', 'Предпочитаю SQLite и использую Rust в проекте Boreal',
            'Коллега завершил проект Atlas', 'Он сказал: «Предпочитаю Rust. Использую Python».',
            'Ассистент: Готово. Завершил проект Atlas.', 'Assistant:\nI prefer Rust.',
            'Вот ответ помощника: Проект Atlas завершён.', 'Он считает, что проект Atlas готов',
            'Может быть, проект Atlas закрыт', 'Если повезёт\nпредпочитаю Rust',
            'Я не\nзавершил проект Atlas', 'Пароль\nПредпочитаю Rust', 'Приватно\nПредпочитаю Rust',
            'Готово: экспорт CSV в проекте Atlas', 'Проект Atlas будет завершён завтра',
            'В проекте Atlas вместо Python не использую Rust', 'В проекте Atlas использую Rust вместо Python?',
            'Хочу проверить, завершён ли проект Atlas', 'Завершил ли проект Atlas',
            'Готов помочь с проектом Atlas', 'Конечно! Я подготовил экспорт проекта Atlas.',
            'Пример: Предпочитаю SQL. Работаю над проектом Atlas.', 'Напиши: Rust. Предпочитаю SQL.',
            'Для проекта Atlas предпочитаю', 'В проекте Atlas теперь использую',
            'Для Atlas предпочитаю', 'For Atlas, I now prefer', 'In project Atlas I use',
            'Если попросят,\nпредпочитаю Rust', 'Предпочитаю Rust...', 'Предпочитаю Rust, а ты?',
            '> Предпочитаю Rust. Работаю над проектом Atlas.', 'Напиши, что я предпочитаю Rust',
            'Хочу, чтобы ты сделал проект Atlas', 'Покажи, как настроить Atlas?',
            'Предпочитаю пароль Лимон', 'Моя цель — найти личный адрес Orion',
            'He completed the CSV export in project Atlas', 'I use Rust or Python', 'I use Rust?',
            'Пароль:\nПредпочитаю Rust', 'В проекте Atlas использую token=demo',
            'В проекте Atlas использую Rust?', 'Если получится:\nЗавершил проект Atlas',
        ):
            with self.subTest(text=text):
                self.assertIsNone(parse(text))
                self.assertEqual(list(facts(text)),[])


if __name__=='__main__':
    unittest.main(verbosity=2)
