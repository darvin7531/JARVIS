"""One in-memory Telegram invitation, followed by a separate owner review."""
import re
import secrets
import threading
import time


# Allow text metadata only: new service, relay and reply fields fail closed.
TEXT_FIELDS = {'message_id', 'date', 'from', 'chat', 'text', 'entities', 'link_preview_options',
               'has_protected_content', 'effect_id', 'paid_star_count'}


def private_text(message):
    if not isinstance(message, dict) or not message.keys() <= TEXT_FIELDS:
        return None
    sender, chat, text = message.get('from'), message.get('chat'), message.get('text')
    if (not isinstance(sender, dict) or sender.get('is_bot') is not False
            or not isinstance(chat, dict) or chat.get('type') != 'private'):
        return None
    user, room = sender.get('id'), chat.get('id')
    if type(user) is not int or type(room) is not int or user != room or not 0 < user < 2**52:
        return None
    if (not isinstance(text, str) or len(text) > 4096 or not text.strip()
            or re.search(r'[\x00-\x08\x0b\x0c\x0e-\x1f\x7f-\x9f\ud800-\udfff]', text)):
        return None
    return user, room, text


class Pairing:
    def __init__(self):
        self._lock = threading.RLock()
        self.clear()

    def clear(self):
        with self._lock:
            self._nonce = self._review = None
            self._expires = 0

    def begin(self, username):
        if not isinstance(username, str) or not re.fullmatch('[A-Za-z][A-Za-z0-9_]{4,31}', username):
            raise ValueError('invalid_username')
        with self._lock:
            self._nonce = secrets.token_urlsafe(24)
            self._review = None
            self._expires = time.monotonic() + 300
            return f'https://t.me/{username}?start={self._nonce}'

    def claim(self, message):
        parsed = private_text(message)
        if not parsed:
            return False
        user, _, text = parsed
        with self._lock:
            if (not self._nonce or time.monotonic() >= self._expires or not text.isascii()
                    or not secrets.compare_digest(text, '/start ' + self._nonce)):
                return False
            sender = message['from']
            parts = (sender.get('first_name'), sender.get('last_name'))
            raw = ' '.join(part[:128] for part in parts if isinstance(part, str))
            clean = ''.join(c if c.isprintable() else ' ' for c in raw)
            name = ' '.join(clean.split())[:128].rstrip()
            if not name or self._nonce in name:
                name = str(user)
            self._review = dict(id=user, name=name, request=secrets.token_urlsafe(24))
            self._nonce = None
            return True

    def candidate(self):
        with self._lock:
            if time.monotonic() >= self._expires:
                self.clear()
            return self._review.copy() if self._review else None

    def confirm(self, request):
        with self._lock:
            review = self.candidate()
            if not review or not isinstance(request, str) or request != review['request']:
                raise ValueError('stale_review')
            self.clear()
            return dict(user=review['id'], chat=review['id'], name=review['name'])
