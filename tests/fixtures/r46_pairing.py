"""Offline Bot API messages and one-use owner review."""
from pathlib import Path
import re
import sys
import unittest
from unittest.mock import patch

sys.path.insert(0, str(Path(__file__).resolve().parents[2] / 'web'))
from telegram_pair import Pairing, private_text


USER = 8_123_456_789


def message(text, user=USER):
    return {'message_id':17, 'date':1780000000, 'text':text,
            'from':dict(id=user, is_bot=False, first_name='  Анна\n', last_name='\u202e Мирова', language_code='ru'),
            'chat':dict(id=user, type='private', first_name='Анна'),
            'entities':[dict(type='bot_command', offset=0, length=6)]}


class PairingTests(unittest.TestCase):
    def setUp(self):
        self.pair = Pairing()

    def begin(self):
        link = self.pair.begin('Example_bot')
        match = re.fullmatch(r'https://t\.me/Example_bot\?start=([A-Za-z0-9_-]{22,64})', link)
        self.assertIsNotNone(match)
        return '/start ' + match[1]

    def stale(self, request):
        with self.assertRaisesRegex(ValueError, '^stale_review$'):
            self.pair.confirm(request)

    def test_owner_confirms_first_sender_once(self):
        start = self.begin()
        for text in ('/start', start + ' ', ' ' + start, start + '\n', start + 'x', '/start неверно'):
            self.assertFalse(self.pair.claim(message(text)))
        self.assertIsNone(self.pair.candidate())
        self.assertTrue(self.pair.claim(message(start)))
        review = self.pair.candidate()
        request = review['request']
        self.assertIsInstance(request, str)
        self.assertTrue(request)
        self.assertNotIn(start.split()[1], repr(review))
        self.assertEqual(review, dict(id=USER, name='Анна Мирова', request=request))
        review['id'] = 1
        self.assertFalse(self.pair.claim(message(start, 1)))
        self.assertFalse(self.pair.claim(message(start)))
        self.stale(start.split()[1])
        self.stale(None)
        self.assertEqual(self.pair.candidate()['id'], USER)
        self.assertEqual(self.pair.confirm(request), dict(user=USER, chat=USER, name='Анна Мирова'))
        self.assertIsNone(self.pair.candidate())
        self.stale(request)
        self.assertFalse(self.pair.claim(message(start)))

    def test_private_text_only(self):
        start = self.begin()
        msg = message(start)
        self.assertEqual(private_text(msg), (USER, USER, start))
        plain = message('  Привет 👋\nмир')
        del plain['entities']
        self.assertEqual(private_text(plain), (USER, USER, plain['text']))
        invalid = [None, {}, {'message':msg}, {'edited_message':msg}, dict(msg, chat=None),
                   dict(msg, chat=dict(id=1, type='private')), dict(msg, chat=dict(id=USER, type='group')),
                   message(True), message(start, 0), message(start, -1), message(start, 2**52),
                   message(start, '123'), message(start, 1.0), message(start, True),
                   dict(msg, chat=dict(id=float(USER), type='private'))]
        for sender in (None, {}, dict(id=USER), dict(id=USER, is_bot=True), dict(id=USER, is_bot=0)):
            invalid.append({**msg, 'from':sender})
        for key in ('forward_origin', 'forward_from', 'forward_date', 'reply_to_message', 'external_reply',
                    'edit_date', 'sender_chat', 'via_bot', 'business_connection_id', 'pinned_message',
                    'new_chat_members', 'web_app_data', 'photo', 'caption'):
            invalid.append({**msg, key:{}})
        for item in invalid + [message(t) for t in (None, [], '', '  ', 'a\0b', '\ud800', 'x' * 4097)]:
            self.assertIsNone(private_text(item))
            self.assertFalse(self.pair.claim(item))
        self.assertTrue(self.pair.claim(msg))

    def test_link_and_display_name_are_bounded(self):
        for username in (None, '', 'bad/bot', 'bot?x=', 'a' * 33):
            with self.assertRaises(ValueError):
                self.pair.begin(username)
        msg = message(self.begin())
        msg['from']['first_name'] = 'Ж' * 1000
        self.assertTrue(self.pair.claim(msg))
        self.assertTrue(0 < len(self.pair.candidate()['name']) <= 128)

    def test_restart_and_clear_cancel_both_phases(self):
        old = self.begin()
        start = self.begin()
        self.assertFalse(self.pair.claim(message(old)))
        self.assertTrue(self.pair.claim(message(start)))
        request = self.pair.candidate()['request']
        self.assertTrue(self.pair.claim(message(self.begin(), 1)))
        self.stale(request)
        current = self.pair.candidate()['request']
        self.pair.clear()
        self.assertIsNone(self.pair.candidate())
        self.stale(current)
        start = self.begin()
        self.pair.clear()
        self.assertFalse(self.pair.claim(message(start)))

    @patch('telegram_pair.time.monotonic', return_value=100)
    def test_expiry_runs_from_begin(self, clock):
        start = self.begin()
        clock.return_value = 400
        self.assertFalse(self.pair.claim(message(start)))
        start = self.begin()
        clock.return_value = 699
        self.assertTrue(self.pair.claim(message(start)))
        request = self.pair.candidate()['request']
        clock.return_value = 700
        self.stale(request)
        self.assertIsNone(self.pair.candidate())


if __name__ == '__main__':
    unittest.main()
