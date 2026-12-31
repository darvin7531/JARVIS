"""One fixed-origin Bot API request at a time. Never replay a send."""
import asyncio
import json
import re

from mcp_remote import _read, _session, _unique


async def _call(token, method, **fields):
    if not isinstance(token, str) or not re.fullmatch(r'[1-9][0-9]{0,15}:[A-Za-z0-9_-]{35}', token):
        raise ValueError('telegram_token')
    url = f'https://api.telegram.org/bot{token}/{method}'
    try:
        async with asyncio.timeout(30 if method == 'getUpdates' else 10), _session(url, {}) as (client, target):
            async with client.post(target, json=fields, allow_redirects=False) as response:
                status = response.status
                if (response.content_type != 'application/json' or
                        response.headers.get('Content-Encoding', 'identity') != 'identity'):
                    raise ValueError()
                body = await _read(response, 512 * 1024)
                reply = json.loads(body.decode(), object_pairs_hook=_unique)
    except (ValueError, TimeoutError):
        # Drop even the exception context: the request URL contains the credential.
        reply = None
    if isinstance(reply, dict):
        if status == 200 and reply.get('ok') is True and 'error_code' not in reply:
            return reply.get('result')
        code = reply.get('error_code')
        if (reply.get('ok') is False and 'result' not in reply and type(code) is int
                and 400 <= code < 500 and status in (200, code)):
            raise ValueError('telegram_token' if code == 401 else 'telegram_rejected')
    raise ValueError('telegram_unavailable')


async def identify(token: str) -> dict:
    bot = await _call(token, 'getMe')
    if (not isinstance(bot, dict) or bot.get('is_bot') is not True or type(bot.get('id')) is not int
            or str(bot['id']) != token.split(':')[0] or not isinstance(bot.get('username'), str)
            or not re.fullmatch(r'[A-Za-z][A-Za-z0-9_]{4,31}', bot['username'])):
        raise ValueError('telegram_token')
    webhook = await _call(token, 'getWebhookInfo')
    if not isinstance(webhook, dict) or not isinstance(webhook.get('url'), str):
        raise ValueError('telegram_unavailable')
    if webhook['url']:
        raise ValueError('telegram_webhook')
    return dict(id=bot['id'], username=bot['username'])


async def updates(token: str, offset: int) -> list:
    if type(offset) is not int or not 0 <= offset <= 2**31 - 1:
        raise ValueError('telegram_rejected')
    batch = await _call(token, 'getUpdates', offset=offset, timeout=20, limit=10, allowed_updates=['message'])
    if not isinstance(batch, list) or len(batch) > 10:
        raise ValueError('telegram_unavailable')
    for update in batch:
        if (not isinstance(update, dict) or type(update.get('update_id')) is not int
                or not offset <= update['update_id'] < 2**31 - 1):
            raise ValueError('telegram_unavailable')
        offset = update['update_id'] + 1
    messages = [update for update in batch if isinstance(update.get('message'), dict)]
    # A trailing unsupported update still needs acknowledgement, without its payload.
    if batch and not isinstance(batch[-1].get('message'), dict):
        messages.append(dict(update_id=batch[-1]['update_id']))
    return messages


async def send(token: str, chat_id: int, text: str) -> int:
    if (type(chat_id) is not int or not 0 < chat_id < 2**52
            or not isinstance(text, str) or not 1 <= len(text) <= 4096):
        raise ValueError('telegram_rejected')
    sent = await _call(token, 'sendMessage', chat_id=chat_id, text=text,
                       link_preview_options=dict(is_disabled=True))
    if (not isinstance(sent, dict) or type(sent.get('message_id')) is not int or sent['message_id'] <= 0
            or not isinstance(sent.get('chat'), dict) or type(sent['chat'].get('id')) is not int
            or sent['chat']['id'] != chat_id):
        raise ValueError('telegram_unavailable')
    return sent['message_id']
