"""Conservative numeric evidence from simple, rectangular HTML tables."""
from html.parser import HTMLParser
import re

CONTROL=re.compile(r'[\u00ad\u200b-\u200f\u202a-\u202e\u2060-\u206f\ufeff]')


class Tables(HTMLParser):
    def __init__(self):
        super().__init__()
        self.depth=0
        self.rows=[]
        self.header=self.row=self.cell=None
        self.invalid=False
        self.hidden=[]

    def handle_starttag(self,tag,attrs):
        if tag in ('script','style','template','noscript','nav','footer','aside','form','svg','iframe'):
            if self.depth:self.invalid=True
            self.hidden.append(tag)
        if self.hidden:return
        if tag=='table':
            self.depth+=1
            self.invalid=self.depth!=1
            self.header=self.row=self.cell=None
        if not self.depth or self.invalid:return
        if any(k in ('hidden','rowspan','colspan','style','aria-hidden') for k,_ in attrs):
            self.invalid=True
        elif tag in ('thead','tbody','tfoot','table'):return
        elif tag=='tr' and self.row is None:self.row=[]
        elif tag in ('th','td') and self.row is not None and self.cell is None:
            self.cell=tag
            self.parts=[]
        else:self.invalid=True

    def handle_data(self,data):
        if self.hidden or not self.depth or self.invalid:return
        if self.cell:self.parts.append(data)
        elif data.strip():self.invalid=True

    def handle_endtag(self,tag):
        if self.hidden:
            if self.hidden[-1]==tag:self.hidden.pop()
            return
        if not self.depth:return
        if tag=='table':
            self.depth-=1
            return
        if self.invalid:return
        if tag in ('thead','tbody','tfoot'):return
        if tag==self.cell:
            text=' '.join(''.join(self.parts).split())
            if len(text)>140 or not text.isprintable() or len(self.row)>=24:self.invalid=True
            else:self.row.append((tag,text))
            self.cell=None
        elif tag=='tr' and self.row and self.cell is None:
            tags,values=zip(*self.row)
            if self.header is None and set(tags)=={'th'} and len(set(values))==len(values):
                self.header=values
            elif (self.header and len(values)==len(self.header) and set(tags[1:])=={'td'}
                  and len(self.rows)<256):
                self.rows.append((self.header,values))
            else:self.invalid=True
            self.row=None
        else:self.invalid=True


def measurement(raw,terms,words,noise):
    table=Tables()
    try:table.feed(raw);table.close()
    except (AssertionError,ValueError):return None
    matches=set()
    for header,row in table.rows:
        subject=words(row[0])
        if not subject or not subject<terms or CONTROL.search(row[0]):continue
        for label,value in zip(header[1:],row[1:]):
            if not terms<=subject|words(label) or CONTROL.search(label):continue
            if not re.fullmatch(r'[+−-]?\d{1,9}(?:[.,]\d{1,6})?(?: ?[%°a-zа-я/²³]{1,10})?',value):continue
            line=f'{row[0]} — {label}: {value}'
            if not line.isprintable() or noise.search(line) or re.search(r'://|www\.|[<>]',line,re.I):continue
            matches.add(line)
    return matches.pop() if len(matches)==1 else None
