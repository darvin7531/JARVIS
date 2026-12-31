"""Telegram delivery references only. The caller commits claims before network I/O."""


def init(db):
    db.execute('''CREATE TABLE IF NOT EXISTS telegram_outbox(
        chat TEXT NOT NULL, seq INTEGER NOT NULL, status TEXT NOT NULL, PRIMARY KEY(chat,seq),
        FOREIGN KEY(chat,seq) REFERENCES turns(chat,seq) ON DELETE CASCADE)''')
    db.execute('''CREATE TABLE IF NOT EXISTS telegram_notices(
        id INTEGER PRIMARY KEY AUTOINCREMENT, chat TEXT NOT NULL, seq INTEGER NOT NULL,
        UNIQUE(chat,seq), FOREIGN KEY(chat,seq) REFERENCES watch_notices(chat,seq) ON DELETE CASCADE)''')
    db.execute('''CREATE TRIGGER IF NOT EXISTS telegram_notice_added AFTER INSERT ON watch_notices
        BEGIN INSERT INTO telegram_notices(chat,seq) VALUES(NEW.chat,NEW.seq); END''')
    db.execute('''CREATE TABLE IF NOT EXISTS telegram_tasks(
        id INTEGER PRIMARY KEY AUTOINCREMENT, job TEXT NOT NULL UNIQUE REFERENCES agent_jobs(id) ON DELETE CASCADE)''')
    # Jobs.finish settles the turn and removes chat_work immediately after this update.
    db.execute('''CREATE TRIGGER IF NOT EXISTS telegram_task_done AFTER UPDATE OF status ON agent_jobs
        WHEN NEW.status='done' AND OLD.status!='done' AND NEW.unread=1 AND NOT EXISTS(
            SELECT 1 FROM telegram_outbox o JOIN chat_work w USING(chat,seq), json_each(w.jobs) j
            WHERE j.value=NEW.id)
        BEGIN INSERT INTO telegram_tasks(job) VALUES(NEW.id); END''')


def track(db,chat,seq):
    db.execute("INSERT INTO telegram_outbox VALUES(?,?,'pending')",(chat,seq))


def clear(db):
    db.execute('DELETE FROM telegram_outbox')


def claim(db) -> str | None:
    # A connection context alone does not start a transaction before SELECT.
    if not db.in_transaction:
        db.execute('BEGIN IMMEDIATE')
    rows = db.execute("""SELECT o.chat,o.seq,w.jobs,t.reply FROM telegram_outbox o
        JOIN turns t USING(chat,seq) LEFT JOIN chat_work w USING(chat,seq)
        WHERE (w.chat IS NULL AND t.reply!='') OR (w.chat IS NOT NULL AND o.status='pending')
        ORDER BY o.rowid""")
    for chat,seq,jobs,reply in rows:
        if jobs is None:
            db.execute('DELETE FROM telegram_outbox WHERE chat=? AND seq=?',(chat,seq))
            return reply if len(reply)<=3800 else 'Откройте панель JARVIS, чтобы прочитать полный ответ.'
        if db.execute("""SELECT 1 FROM json_each(?) j JOIN agent_jobs a ON a.id=j.value
                         WHERE a.status IN ('review','share','checkpoint')""",(jobs,)).fetchone():
            db.execute("UPDATE telegram_outbox SET status='notified' WHERE chat=? AND seq=?",(chat,seq))
            return 'Откройте очередь JARVIS в панели для продолжения.'
    return None


def notice_marker(db) -> int:
    # Keep the high-water mark even after the owner deletes the newest chat.
    return db.execute("SELECT coalesce(max(seq),0) FROM sqlite_sequence WHERE name='telegram_notices'").fetchone()[0]


def new_notices(db,marker) -> tuple[int,bool]:
    latest = notice_marker(db)
    found = db.execute('''SELECT 1 FROM telegram_notices n JOIN watch_notices w USING(chat,seq)
                          WHERE n.id>? AND n.id<=? AND w.unread=1 LIMIT 1''',(marker,latest)).fetchone()
    return latest,found is not None


def task_marker(db) -> int:
    return db.execute("SELECT coalesce(max(seq),0) FROM sqlite_sequence WHERE name='telegram_tasks'").fetchone()[0]


def new_tasks(db,marker) -> tuple[int,bool]:
    latest = task_marker(db)
    found = db.execute('''SELECT 1 FROM telegram_tasks t JOIN agent_jobs a ON a.id=t.job
                          WHERE t.id>? AND t.id<=? AND a.status='done' AND a.unread=1 LIMIT 1''',(marker,latest)).fetchone()
    return latest,found is not None
