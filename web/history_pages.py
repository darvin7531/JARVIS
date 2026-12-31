"""Read a bounded window of saved turns without changing model context."""
import json

from extensions import require
from sessions import revision


def page(sessions, data):
    require(type(data) is dict and set(data) in ({'id'}, {'id','revision','before'}), 'invalid_request')
    expected = revision(data['revision']) if 'before' in data else None
    chat = sessions.get(data['id'], expected)
    before = chat['count'] + 1
    if 'before' in data:
        before = data['before']
        require(type(before) is int and 1 < before <= chat['count'], 'invalid_request')

    # Acknowledging a watch marks the whole conversation seen, including older notices.
    db = sessions.db
    if db.execute('SELECT 1 FROM watch_notices WHERE chat=? LIMIT 1', (chat['id'],)).fetchone():
        require('before' not in data, 'invalid_request')
        return dict(sessions.handle('session.open', data), before=None)

    rows = db.execute('''SELECT seq,text,reply,model,tokens,jobs,estimated_turns.seq AS estimated FROM turns
        LEFT JOIN estimated_turns USING(chat,seq)
        LEFT JOIN chat_work USING(chat,seq)
        WHERE chat=? AND seq<? ORDER BY seq DESC LIMIT 32''', (chat['id'],before)).fetchall()
    turns = []
    for row in reversed(rows):
        turn = dict(text=row['text'],reply=row['reply'],model=row['model'],tokens=row['tokens'])
        if row['estimated'] is not None:
            turn['estimated'] = True
        if row['jobs'] is not None:
            turn['jobs'] = json.loads(row['jobs'])
        turns.append(turn)
    first = rows[-1]['seq'] if rows else 0
    return dict(chat, turns=turns, before=first if first>1 else None)
