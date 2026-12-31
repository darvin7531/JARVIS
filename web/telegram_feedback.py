"""Local owner reactions to the exact findings included in a verified Telegram reply."""
import json
import time

from extensions import require


ACTIONS = {'прочитано':'read','больше такого':'more','меньше такого':'less',
           'приостанови наблюдение':'pause'}
RESULT = {'read':'Отмечено как прочитанное.', 'more':'Буду отмечать такие изменения как важные.',
          'less':'Буду сохранять изменения в заметках без уведомлений.',
          'pause':'Наблюдение приостановлено.'}
REVIEW = 'Настройки не изменены. Проверьте наблюдение в панели JARVIS.'


def action(text):
    return ACTIONS.get(' '.join(text.casefold().split()).rstrip('.!'))


def revision(db,ids):
    row = db.execute("""SELECT v.revision FROM telegram_notices n JOIN watch_notices w USING(chat,seq)
                        JOIN watches v ON v.id=w.watch_id WHERE n.id=?""",(ids[0],)).fetchone()
    return row[0] if row else None


def apply(watches,mid,ids,choice,advance):
    db = watches.db
    keys = json.dumps(ids)
    rows = db.execute("""SELECT w.watch_id FROM telegram_notices n JOIN watch_notices w USING(chat,seq)
                         WHERE n.id IN (SELECT value FROM json_each(?))""",(keys,)).fetchall()
    require(ids and len(rows)==len(ids),'stale_review')

    def commit():
        db.execute("""UPDATE watch_notices SET unread=0 WHERE (chat,seq) IN
                      (SELECT chat,seq FROM telegram_notices WHERE id IN (SELECT value FROM json_each(?)))""",(keys,))
        if choice!='read':
            # Only a change made through this receipt may refresh its own revision.
            db.execute('UPDATE telegram_thread_notices SET revision=? WHERE message_id=?',(revision(db,ids),mid))
        advance()

    if choice=='read':
        with db:
            commit()
    else:
        targets = {row[0] for row in rows}
        require(len(targets)==1 and None not in targets,'stale_review')
        row = db.execute('SELECT * FROM watches WHERE id=?',(targets.pop(),)).fetchone()
        require(row and row['due'] is not None,'stale_review')
        item = watches.describe(row)
        require(not item['running'] and not item.get('pending') and
                ('until' not in item or item['until']>time.time()),'stale_review')
        saved = db.execute('SELECT revision FROM telegram_thread_notices WHERE message_id=?',(mid,)).fetchone()
        require(saved and saved[0]==item['revision'],'stale_review')
        data = dict(id=item['id'],revision=saved[0])
        if choice=='pause':
            watches.handle('watch.pause',data,on_change=commit)
        else:
            watches.handle('watch.feedback',dict(data,value=choice),on_change=commit)
    return RESULT[choice]
