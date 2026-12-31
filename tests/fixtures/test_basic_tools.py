from pathlib import Path
import sys
import unittest

sys.path.insert(0, str(Path(__file__).resolve().parents[2] / 'web'))
from basic_tools import ACTIONS, run


class BasicTools(unittest.TestCase):
    def test_catalog(self):
        self.assertEqual(set(ACTIONS), {'calc', 'units', 'sort', 'dedupe', 'stats', 'json'})
        for description in ACTIONS.values():
            self.assertRegex(description, '[а-яА-Я]')

    def test_arithmetic(self):
        self.assertEqual(run('calc', ' 2 + 3 * -(4 - 1) '), '-7')
        self.assertEqual(run('calc', '0.1 + 0,2'), '0.3')
        self.assertEqual(run('calc', '8 / 2 / 2'), '2')
        self.assertEqual(run('calc', '1 / 3 * 3'), '1')
        self.assertEqual(run('calc', '9007199254740993 + 1'), '9007199254740994')

    def test_units(self):
        for request, expected in (
            ('2 км в м', '2000 м'), ('12 in to cm', '30.48 cm'),
            ('1,5 кг в г', '1500 г'), ('500 g to kg', '0.5 kg'),
            ('1 ч в мин', '60 мин'), ('90 min to h', '1.5 h'),
            ('32°F to °C', '0 °C'), ('-40 °С в °F', '-40 °F'),
            ('0 C to K', '273.15 K'), ('273.15 K to F', '32 F'),
        ):
            with self.subTest(request=request):
                self.assertEqual(run('units', request), expected)

    def test_text(self):
        self.assertEqual(run('sort', 'Я\nа\nБ\nа'), 'а\nа\nБ\nЯ')
        self.assertEqual(run('dedupe', 'В\r\nа\r\nВ\r\nв'), 'В\nа\nв')
        self.assertEqual(run('stats', 'а б\nв'), 'Строк: 2, слов: 3, символов: 5')
        self.assertEqual(run('json', '{"я":[true,null]}'), '{\n  "я": [\n    true,\n    null\n  ]\n}')

    def test_invalid_requests(self):
        for action, cases in (
            ('calc', ('', None, '1 / (2 - 2)', '1 2', '(1', '1)', '1+', '2(3)',
                      '2 ** 10000000', '1e100', 'abs(-2)', '__import__("os")',
                      '1+' * 5000 + '1', '(' * 40 + '1' + ')' * 40)),
            ('units', ('1 kg to m', '2 км в ч', '1 x to y', 'NaN C to F', '1 m to km extra')),
            ('json', ('{', '[NaN]', '1e9999', '{"a":1,"a":2}', '[' * 2000 + ']' * 2000)),
            ('sort', ('x' * 100000,)), ('unknown', ('text',)), ([], ('text',)),
        ):
            for text in cases:
                with self.subTest(action=action, text=text), self.assertRaisesRegex(ValueError, '^invalid_request$'):
                    run(action, text)


if __name__ == '__main__':
    unittest.main()
