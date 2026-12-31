"""Receipts for one binding. The caller clears them on revocation and owns commits."""
import hashlib
import time

from telegram_pair import TEXT_FIELDS, private_text


TTL = 7 * 86400


def init(db):
    db.execute('''CREATE TABLE IF NOT EXISTS telegram_thread(
        message_id INTEGER PRIMARY KEY, digest BLOB NOT NULL, sent REAL NOT NULL)''')


def clear(db):
    db.execute('DELETE FROM telegram_thread')


def _payload(message_id, text):
    if (type(message_id) is not int or not 0 < message_id < 2**63
            or not isinstance(text, str) or len(text) > 4096 or not text.strip()):
        return None
    try:
        return text.encode()
    except UnicodeEncodeError:
        return None


def remember(db, message_id, text):
    raw = _payload(message_id, text)
    if not raw:
        return
    now = time.time()
    db.execute('INSERT OR REPLACE INTO telegram_thread VALUES(?,?,?)',
               (message_id, hashlib.sha256(raw).digest(), now))
    db.execute('''DELETE FROM telegram_thread WHERE message_id NOT IN (
        SELECT message_id FROM telegram_thread WHERE sent > ? AND sent <= ?
        ORDER BY sent DESC, message_id DESC LIMIT 64)''', (now - TTL, now))


def reply(db, message, bot_id):
    if not isinstance(message, dict):
        return None
    outer = message.copy()
    target = outer.pop('reply_to_message', None)
    source = private_text(outer)
    if not source or not isinstance(target, dict) or not target.keys() <= TEXT_FIELDS:
        return None
    user, room, question = source
    sender, chat = target.get('from'), target.get('chat')
    if (type(bot_id) is not int or not 0 < bot_id < 2**52
            or not isinstance(sender, dict) or sender.get('is_bot') is not True
            or type(sender.get('id')) is not int or sender['id'] != bot_id
            or not isinstance(chat, dict) or chat.get('type') != 'private'
            or type(chat.get('id')) is not int or chat['id'] != room):
        return None
    mid = target.get('message_id')
    raw = _payload(mid, target.get('text'))
    budget = 4096 - 200 - len(question.encode())
    if not raw or budget <= 0:
        return None
    now = time.time()
    if not db.execute('''SELECT 1 FROM telegram_thread WHERE message_id=? AND digest=?
                         AND sent > ? AND sent <= ?''',
                      (mid, hashlib.sha256(raw).digest(), now - TTL, now)).fetchone():
        return None
    context = raw[:budget].decode(errors='ignore')
    return (user, room, question, context) if context.strip() else None
