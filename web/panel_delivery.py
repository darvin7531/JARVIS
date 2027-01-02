"""Choose one foreground tab or the linked Telegram channel for a new alert."""
import re
import secrets
import time

from extensions import require
import telegram_content as content
import telegram_delivery as delivery


# Persist only delivery cursors. Tab leases and unconfirmed offers expire on restart.
STREAMS = (('notices','notice_text','marker',delivery.notice_marker,content.notice),
           ('tasks','task_text','task_marker',delivery.task_marker,content.task))


class PanelDelivery:
    clock = staticmethod(time.monotonic)

    def __init__(self,channel):
        self.bot = channel
        self.clear()

    def clear(self):
        self.tabs = {}
        self.offer = None

    def active(self):
        now = self.clock()
        self.tabs = {tab:until for tab,until in self.tabs.items() if until>now}
        if self.offer and self.offer[0] not in self.tabs:
            self.offer = None
        return bool(self.tabs)

    def pending(self):
        s = self.bot.settings
        row = self.bot.channel()
        return any(s[flag] and latest(self.bot.db)>row[column]
                   for flag,_,column,latest,_ in STREAMS)

    def advance(self,column,marker):
        # Column names only come from STREAMS; never trust a cursor from the browser.
        self.bot.db.execute(f'UPDATE telegram_channel SET {column}=?',(marker,))

    def next(self,web=False,*,included=None):
        db,s = self.bot.db,self.bot.settings
        row = self.bot.channel()
        for flag,details,column,latest,read in STREAMS:
            if not s[flag] or latest(db)<=row[column]:
                continue
            selected=[]
            marker,text = read(db,row[column],web or s[details],included=selected)
            if not web or not text:
                self.advance(column,marker)
            if not text:continue
            if web:return column,marker,text
            if flag=='tasks':
                return delivery.attempt(db,'task',job=selected[0]),text
            if included is not None:included.extend(selected)
            # A neutral alert has no feedback IDs. Link to the first unread finding in its range.
            ref=db.execute('''SELECT n.chat,n.seq FROM telegram_notices n JOIN watch_notices w USING(chat,seq)
                WHERE n.id>? AND n.id<=? AND w.unread=1 ORDER BY n.id LIMIT 1''',(row[column],marker)).fetchone()
            return delivery.attempt(db,'notice',*ref),text
        return None

    def handle(self,op,data):
        tab = data.get('tab')
        require(isinstance(tab,str) and re.fullmatch('[a-f0-9]{32}',tab),'invalid_request')
        offered = self.offer
        self.active()
        if op=='panel.received':
            require(set(data)=={'tab','ticket'} and isinstance(data['ticket'],str),'invalid_request')
            if not self.offer or self.offer[:2]!=(tab,data['ticket']):
                return False
            with self.bot.db:
                self.advance(*self.offer[2:])
            self.offer = None
            return True
        require(op=='panel.presence' and set(data)=={'tab','active'} and type(data['active']) is bool,
                'invalid_request')
        if not data['active']:
            self.tabs.pop(tab,None)
            self.active()
            return None
        # An unacknowledged display must not renew itself indefinitely.
        if offered and offered[0]==tab:
            return None
        if len(self.tabs)>=16 and tab not in self.tabs:
            self.tabs.pop(min(self.tabs,key=self.tabs.get))
        self.tabs[tab] = self.clock()+18
        if self.offer or not self.bot.settings['linked']:
            return None
        with self.bot.db:
            item = self.next(web=True)
        if item:
            column,marker,text = item
            ticket = secrets.token_urlsafe(18)
            self.offer = tab,ticket,column,marker
            return dict(ticket=ticket,text=text)
