"""Receipts for one binding. The caller clears them on revocation and owns commits."""
import hashlib
import json
import time

from telegram_pair import TEXT_FIELDS, private_text


TTL = 7 * 86400


def init(db):
    db.execute('''CREATE TABLE IF NOT EXISTS telegram_thread(
        message_id INTEGER PRIMARY KEY, digest BLOB NOT NULL, sent REAL NOT NULL)''')
    db.execute('''CREATE TABLE IF NOT EXISTS telegram_thread_notices(
        message_id INTEGER PRIMARY KEY, ids TEXT NOT NULL)''')
    if 'revision' not in {r[1] for r in db.execute('PRAGMA table_info(telegram_thread_notices)')}:
        db.execute('ALTER TABLE telegram_thread_notices ADD COLUMN revision INTEGER')
    db.execute('''CREATE TRIGGER IF NOT EXISTS telegram_thread_removed AFTER DELETE ON telegram_thread
        BEGIN DELETE FROM telegram_thread_notices WHERE message_id=OLD.message_id; END''')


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


def _valid_ids(ids):
    return (type(ids) in (tuple, list) and 0 < len(ids) <= 256
            and all(type(i) is int and 0 < i < 2**63 for i in ids)
            and len(set(ids)) == len(ids))


def remember(db, message_id, text, *, notices=(), revision=None):
    raw = _payload(message_id, text)
    if not raw:
        return
    now = time.time()
    # SQLite REPLACE does not reliably fire the delete trigger for a reused ID.
    db.execute('DELETE FROM telegram_thread WHERE message_id=?', (message_id,))
    db.execute('INSERT INTO telegram_thread VALUES(?,?,?)',
               (message_id, hashlib.sha256(raw).digest(), now))
    if _valid_ids(notices):
        db.execute('INSERT INTO telegram_thread_notices(message_id,ids,revision) VALUES(?,?,?)',
                   (message_id, json.dumps(notices, separators=(',', ':')), revision))
    db.execute('''DELETE FROM telegram_thread WHERE message_id NOT IN (
        SELECT message_id FROM telegram_thread WHERE sent > ? AND sent <= ?
        ORDER BY sent DESC, message_id DESC LIMIT 64)''', (now - TTL, now))


def target_message(message, bot_id):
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
    return (source,mid,raw) if raw else None


def _receipt(db, message, bot_id):
    target = target_message(message, bot_id)
    if not target:
        return None
    (user,room,question),mid,raw = target
    budget = 4096 - 200 - len(question.encode())
    if budget <= 0:
        return None
    now = time.time()
    row = db.execute('''SELECT ids FROM telegram_thread LEFT JOIN telegram_thread_notices USING(message_id)
                        WHERE message_id=? AND digest=? AND sent > ? AND sent <= ?''',
                     (mid, hashlib.sha256(raw).digest(), now - TTL, now)).fetchone()
    if not row:
        return None
    context = raw[:budget].decode(errors='ignore')
    return ((user, room, question, context), row[0]) if context.strip() else None


def reply(db, message, bot_id):
    receipt = _receipt(db, message, bot_id)
    return receipt[0] if receipt else None


def notice_ids(db, message, bot_id):
    receipt = _receipt(db, message, bot_id)
    if not receipt or not receipt[1]:
        return ()
    try:
        ids = json.loads(receipt[1])
    except (TypeError, ValueError, RecursionError):
        return ()
    return tuple(ids) if _valid_ids(ids) else ()
