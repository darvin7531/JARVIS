"""Telegram notice references belong to one authenticated outbound receipt."""
from contextlib import closing
import hashlib
from pathlib import Path
import sqlite3
import sys
from tempfile import TemporaryDirectory
import unittest
from unittest.mock import patch

sys.path.insert(0, str(Path(__file__).parent.resolve()))
from r47_thread import BOT, MESSAGE, SENT, thread


class NoticeReceipts(unittest.TestCase):
    def setUp(self):
        self.db = sqlite3.connect(':memory:')
        self.addCleanup(self.db.close)
        thread.init(self.db)

    @patch('telegram_thread.time.time', return_value=100)
    def test_upgrade_restart_and_clear(self, clock):
        with TemporaryDirectory() as root:
            path = Path(root) / 'receipts.db'
            with closing(sqlite3.connect(path)) as db:
                db.execute('''CREATE TABLE telegram_thread(
                    message_id INTEGER PRIMARY KEY, digest BLOB NOT NULL, sent REAL NOT NULL)''')
                db.execute('INSERT INTO telegram_thread VALUES(1,?,100)',
                           (hashlib.sha256(SENT['text'].encode()).digest(),))
                thread.init(db)
                self.assertIsNotNone(thread.reply(db, MESSAGE, BOT))
                self.assertEqual(thread.notice_ids(db, MESSAGE, BOT), ())
                thread.remember(db, 1, SENT['text'], notices=(7, 13, 51))
                db.commit()
            with closing(sqlite3.connect(path)) as db:
                thread.init(db)
                self.assertEqual(thread.notice_ids(db, MESSAGE, BOT), (7, 13, 51))
                self.assertNotIn(SENT['text'], '\n'.join(db.iterdump()))
                thread.clear(db)
                self.assertEqual(thread.notice_ids(db, MESSAGE, BOT), ())
                db.rollback()
                self.assertEqual(thread.notice_ids(db, MESSAGE, BOT), (7, 13, 51))

    @patch('telegram_thread.time.time', return_value=100)
    def test_same_checks_as_reply(self, clock):
        thread.remember(self.db, 1, SENT['text'], notices=(9,))
        self.assertEqual(thread.notice_ids(self.db, MESSAGE, BOT), (9,))
        self.assertEqual(thread.notice_ids(self.db, MESSAGE, BOT + 1), ())
        for msg in (1, SENT, dict(MESSAGE, forward_origin={}), dict(MESSAGE, text='Я' * 2048),
                    dict(MESSAGE, reply_to_message={'message_id': 1}),
                    dict(MESSAGE, reply_to_message=dict(SENT, text=SENT['text'] + '!')),
                    dict(MESSAGE, reply_to_message=dict(SENT, chat=dict(SENT['chat'], id=7)))):
            self.assertEqual(thread.notice_ids(self.db, msg, BOT), ())
        clock.return_value += thread.TTL
        self.assertEqual(thread.notice_ids(self.db, MESSAGE, BOT), ())

    def test_reused_id_replaces_notices_even_for_identical_text(self):
        thread.remember(self.db, 1, SENT['text'], notices=(3, 5))
        thread.remember(self.db, 1, SENT['text'], notices=(11,))
        self.assertEqual(thread.notice_ids(self.db, MESSAGE, BOT), (11,))
        thread.remember(self.db, 1, SENT['text'])
        self.assertEqual(thread.notice_ids(self.db, MESSAGE, BOT), ())
        thread.remember(self.db, 1, 'Другой ответ', notices=(12,))
        self.assertEqual(thread.notice_ids(self.db, MESSAGE, BOT), ())

    def test_bounded_and_no_partial_ids(self):
        for ids in ((3, True), (3, '4'), (3, 0), (3, 2**63), tuple(range(1, 4097))):
            thread.remember(self.db, 1, SENT['text'], notices=ids)
            self.assertEqual(thread.notice_ids(self.db, MESSAGE, BOT), ())
        for mid in range(1, 66):
            thread.remember(self.db, mid, SENT['text'], notices=(mid,))
        self.assertEqual(thread.notice_ids(self.db, MESSAGE, BOT), ())
        self.assertEqual(self.db.execute('SELECT count(*) FROM telegram_thread_notices').fetchone()[0], 64)
        thread.clear(self.db)
        self.assertFalse(self.db.execute('SELECT 1 FROM telegram_thread_notices').fetchone())


if __name__ == '__main__':
    unittest.main()
