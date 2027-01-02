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


def tokens(text):
    return re.findall(r'[^\W_]+',text.casefold().replace('ё','е'))


def requested_field(name,query):
    # Keep names and model numbers intact. Only the leading noun may decline.
    if not name or len(name)>=len(query):return None
    for i in range(len(query)-len(name)+1):
        part=query[i:i+len(name)]
        if part[1:]!=name[1:]:continue
        word=name[0]
        if (part==name or (len(name)>1 and len(word)>=5 and word[-1] in 'ая'
                           and part[0] in (word[:-1]+'и',word[:-1]+'ы'))):
            return query[:i]+query[i+len(name):]



def measurement(raw,topic,noise):
    table=Tables()
    try:table.feed(raw);table.close()
    except (AssertionError,ValueError):return None
    query=tokens(topic)
    matches=set()
    for header,row in table.rows:
        field=requested_field(tokens(row[0]),query)
        if not field or CONTROL.search(row[0]):continue
        for label,value in zip(header[1:],row[1:]):
            if CONTROL.search(label):continue
            # A unit may be omitted from the question, not another qualifier.
            if field not in (tokens(label),tokens(label.partition(',')[0])):continue
            if not re.fullmatch(r'[+−-]?\d{1,9}(?:[.,]\d{1,6})?(?: ?[%°a-zа-я/²³]{1,10})?',value):continue
            line=f'{row[0]} — {label}: {value}'
            if not line.isprintable() or noise.search(line) or re.search(r'://|www\.|[<>]',line,re.I):continue
            matches.add((row[0],label,value))
    return matches.pop() if len(matches)==1 else None
