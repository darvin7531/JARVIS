"""Offline checks for a Telegram reply to one acknowledged outbound text."""
import hashlib
from pathlib import Path
import sqlite3
import sys
import unittest
from unittest.mock import patch

sys.path.insert(0, str(Path(__file__).resolve().parents[2] / 'web'))
import telegram_thread as thread


BOT = 123456789
CHAT = dict(id=8123456789, type='private', username='private_name')
HIDDEN = [dict(type='text_link', offset=0, length=1, url='https://hidden.invalid')]
SENT = {'message_id':1, 'chat':CHAT, 'from':dict(id=BOT, is_bot=True),
        'text':'Результат проверки 🟢', 'entities':HIDDEN}
MESSAGE = {'chat':CHAT, 'from':dict(id=CHAT['id'], is_bot=False), 'message_id':2,
           'text':' Что дальше? ', 'entities':HIDDEN, 'reply_to_message':SENT}


class ThreadTests(unittest.TestCase):
    def setUp(self):
        self.db = sqlite3.connect(':memory:')
        self.addCleanup(self.db.close)
        thread.init(self.db)

    def test_only_confirmed_text_and_no_implicit_commit(self):
        self.assertIsNone(thread.reply(self.db, MESSAGE, BOT))
        thread.remember(self.db, 1, SENT['text'])
        self.assertTrue(self.db.in_transaction)
        self.db.commit()
        thread.init(self.db)
        expected = (CHAT['id'], CHAT['id'], MESSAGE['text'], SENT['text'])
        self.assertEqual(thread.reply(self.db, MESSAGE, BOT), expected)
        self.assertNotIn(SENT['text'], '\n'.join(self.db.iterdump()))
        thread.clear(self.db)
        self.assertIsNone(thread.reply(self.db, MESSAGE, BOT))
        self.db.rollback()
        self.assertEqual(thread.reply(self.db, MESSAGE, BOT), expected)

    def test_reject_relays_edits_and_substitutions(self):
        thread.remember(self.db, 1, SENT['text'])
        self.assertIsNone(thread.reply(self.db, MESSAGE, BOT + 1))
        invalid = [None, {}, SENT, dict(MESSAGE, chat=dict(CHAT, type='group')),
                   dict(MESSAGE, text='\0'), {**MESSAGE, 'from':dict(id=7, is_bot=False)}]
        targets = [None, [], {}, dict(SENT, text=SENT['text'] + ' '), dict(SENT, text='\ud800'),
                   dict(SENT, chat=dict(CHAT, id=7)), dict(SENT, chat=dict(CHAT, type='group')),
                   dict(SENT, chat=dict(CHAT, id=float(CHAT['id']))), dict(SENT, reply_to_message=SENT)]
        for key in ('quote', 'edit_date', 'forward_origin', 'forward_from', 'external_reply', 'via_bot'):
            invalid.append({**MESSAGE, key:{}})
            targets.append({**SENT, key:{}})
        for sender in (None, dict(id=BOT, is_bot=False), dict(id=float(BOT), is_bot=True),
                       dict(id=BOT + 1, is_bot=True), dict(id=BOT, is_bot=1)):
            targets.append({**SENT, 'from':sender})
        for mid in (None, 0, True, 1.0, '1', 3, 2**64):
            targets.append(dict(SENT, message_id=mid))
        for msg in invalid + [dict(MESSAGE, reply_to_message=t) for t in targets]:
            self.assertIsNone(thread.reply(self.db, msg, BOT), msg)
        self.assertIsNotNone(thread.reply(self.db, MESSAGE, BOT))

    @patch('telegram_thread.time.time', return_value=100)
    def test_digest_capacity_and_expiry(self, clock):
        for mid in range(1, 66):
            thread.remember(self.db, mid, SENT['text'])
        rows = self.db.execute('SELECT * FROM telegram_thread ORDER BY message_id').fetchall()
        self.assertEqual(len(rows), 64)
        self.assertEqual(rows[0], (2, hashlib.sha256(SENT['text'].encode()).digest(), 100))
        self.assertIsNone(thread.reply(self.db, MESSAGE, BOT))
        msg = dict(MESSAGE, message_id=66, reply_to_message=dict(SENT, message_id=65))
        clock.return_value += 7 * 86400 - 1
        self.assertIsNotNone(thread.reply(self.db, msg, BOT))
        clock.return_value += 1
        self.assertIsNone(thread.reply(self.db, msg, BOT))
        thread.remember(self.db, 67, SENT['text'])
        self.assertEqual(self.db.execute('SELECT message_id FROM telegram_thread').fetchall(), [(67,)])

    def test_budget_checks_whole_digest_before_clipping_context(self):
        target = dict(SENT, text='🚀' * 2000)
        thread.remember(self.db, 1, target['text'])
        msg = dict(MESSAGE, text='Я' * 1900 + '?', reply_to_message=target)
        _, _, question, context = thread.reply(self.db, msg, BOT)
        self.assertEqual(question, msg['text'])
        self.assertTrue(context and target['text'].startswith(context))
        self.assertLessEqual(len((question + context).encode()) + 200, 4096)
        self.assertIsNone(thread.reply(self.db, dict(msg, text='Я' * 2048), BOT))
        forged = dict(target, text=target['text'][:-1] + '!')
        self.assertIsNone(thread.reply(self.db, dict(msg, reply_to_message=forged), BOT))


if __name__ == '__main__':
    unittest.main()
