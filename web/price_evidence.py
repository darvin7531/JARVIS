"""Local, ruble-only sample from matching product cards, not search snippets."""
import hashlib
import re

import focus
import research


QUESTION = re.compile(r'\b(?:цен[аыуе]?|стоимост[ьи]|сколько (?:(?:в среднем|сейчас|сегодня) )?сто(?:ит|ят))\b',re.I)
DATE = re.compile(r'\b(\d{1,2} (?:января|февраля|марта|апреля|мая|июня|июля|августа|сентября|октября|ноября|декабря) \d{4}'
                  r'|\d{1,2}[./-]\d{1,2}[./-]\d{4}|\d{4}-\d\d-\d\d)\b(?: г(?:ода)?\b)?',re.I)
IGNORE = re.compile(r'\b(?:как(?:ая|ую|ие)|средн(?:яя|юю|ей|ие|ем)|рынке|рыночная|на|за|в|по|сейчас|сегодня|рублях|руб|rub)\b')
UNITS = dict(гб='gb',тб='tb',мб='mb',кг='kg',г='g',мл='ml',л='l',мм='mm',см='cm',вт='w')
SIZE = re.compile(r'\b(\d{1,6}) *('+'|'.join([*UNITS,*UNITS.values()])+r')\b')
PRICE = re.compile(r'(?<![\w.,+−-])([1-9]\d{0,2}(?: \d{3}){1,2}|[1-9]\d{0,8})(?:[.,]00)? *(?:₽|руб(?:ль|ля|лей)?|rub)\.?$')
AMBIGUOUS = re.compile(r'\b\d+ *[.,/×xх–—-] *\d')
NOISE = re.compile(r'://|www\.|капч|captcha|access denied|проверка браузера|[$€₽%?]|\b(?:от|до)(?=\d)|'
                   r'\b(?:usd|eur|rub|руб\w*|от|до|за|вместо|'
                   r'достав\w*|кредит\w*|рассроч\w*|бонус\w*|к[еэ]шбэк|старая|было|нет в наличии|архив\w*|средн\w*|'
                   r'ремонт\w*|чехол|аренд\w*|платеж\w*|дешевле|дороже|б/у)\b')


def requested(topic):
    return bool(QUESTION.search(topic))


def _product(line):
    line = re.sub(r'\b(?:оперативн(?:ая|ую|ой) памят[ьи]|оперативк[аиу]|озу)\b','ram',line)
    line = re.sub(r'\bddr[ -]?(\d)\b',r'ddr\1',line)
    line = re.sub(r'\b(\d{3,5}) *(?:мгц|mhz)\b',r'\1mhz',line)
    sizes = {(n,UNITS.get(unit,unit)) for n,unit in SIZE.findall(line)}
    words = {re.sub(r'(?<=[а-я]{4})(?:ая|ой|ую|а|у|ы|и|я|о|ь)$','',w)
             for w in re.findall(r'[^\W_]+',SIZE.sub(' ',line))}
    return words,sizes


def offer(topic,raw,mime):
    if not requested(topic) or re.search(r'[$€]|\b(?:usd|eur|доллар\w*|евро)\b',topic,re.I):return None
    topic = topic.casefold().replace('ё','е')
    dates = DATE.findall(topic)
    if len(dates)>1:return None
    query = IGNORE.sub(' ',QUESTION.sub(' ',DATE.sub(' ',topic)))
    wanted,sizes = _product(query)
    if not any(w[0].isalpha() for w in wanted) or AMBIGUOUS.search(query):return None
    if 'ram' in wanted and not any(unit in ('mb','gb','tb') for _,unit in sizes):return None
    if mime=='text/html':
        page = research.Article()
        page.skip = page.skip | {'del','s','strike'}
        try:page.feed(raw);page.close()
        except AssertionError:return None
        raw = ' '.join(page.parts)
    elif mime!='text/plain':return None
    heading = ''
    for part in raw.splitlines():
        line = ' '.join(part.casefold().replace('ё','е').split())
        if not line:continue
        previous,heading = heading,''
        if len(line)>240 or not line.isprintable() or focus.NOISE.search(line):continue
        price = PRICE.search(line)
        name = line[:price.start()].strip() if price else line
        # A standalone price can belong only to the immediately preceding product heading.
        if price and re.fullmatch(r'(?:цена *:?)?',name):name = previous
        if not name or NOISE.search(name) or DATE.findall(name)!=dates:continue
        product = DATE.sub(' ',name)
        if AMBIGUOUS.search(product):continue
        words,found = _product(product)
        if not wanted<=words or sizes!=found:continue
        if 'ram' in wanted and (words-wanted)&{'ноутбук','моноблок','компьютер','пк','сервер'}:continue
        if any(w.isdecimal() or re.fullmatch(r'ddr\d',w) for w in words-wanted):continue
        if price:
            # Pin the complete heading, not just the matching words, without storing page text.
            return int(price[1].replace(' ','')),hashlib.sha256(product.encode()).hexdigest()
        heading = name
    return None


def summary(topic,offers):
    sample = {}
    for (price,signature),url in offers:
        if type(price) is not int or price<=0:continue
        try:host = focus.publisher(research.address(url))
        except ValueError:continue
        # Merge sibling shops conservatively, even if a shared suffix reduces the sample.
        sample.setdefault(tuple(host.split('.')[-2:]),(price,url,signature))
    if not sample:return None
    count = len(sample)
    total = sum(price for price,_,_ in sample.values())
    if count==1:
        result = 'Только одно предложение. Недостаточно данных для средней цены.'
    else:
        mean = total/count
        result = f'Средняя цена по выборке ({count}): ≈ {mean:.0f} ₽. Это не средняя цена по рынку.'
    if date:=DATE.search(topic):result = f'Цены на {date[1]}. '+result
    reply='\n'.join([result,*(f'{price} ₽ — {url}' for price,url,_ in sample.values())])
    return total,count,reply,[(url,signature) for _,url,signature in sample.values()]
