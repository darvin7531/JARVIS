"""One reviewed search, then bounded public reads. No model sees queries or page contents."""
import asyncio
import os
import re

import focus
import interests
import price_evidence
import research
import table_evidence
import result_facts
import source_check
from extensions import require
from watch_research import disputed


SEARCH = re.compile(r'(?:(?:ну|так) )?(?:найди|поищи|посмотри|глянь|проверь|узнай|покажи) '
                    r'(?:(?:мне )?(?:в интернете|в сети|в инете|онлайн)|(?:на (?:яндексе|[a-z0-9.-]+\.[a-z]+)))'
                    r'(?:[: ]+(.+))?',re.I|re.S)
SOURCE = re.compile(r'(?<!\S)(?:через|на|с сайта) (яндекс(?:е)?|yandex|wttr\.in|[a-z0-9.-]+\.[a-z]{2,})(?= |$)',re.I)
WEATHER = re.compile(r'^(?:(?:так|ну|а|пожалуйста|глянь|узнай|посмотри|проверь|покажи|скажи|мне|какая|какую|сейчас|сегодня|в интернете|в сети) )*погод[ау](?: |$)',re.I)
CITY = re.compile(r'[а-яёa-z]{2,30}(?:[ -][а-яёa-z]{1,25}){0,3}',re.I)
FORECAST = re.compile(r'\b(?:послезавтра|завтра)\b',re.I)
WHEN = re.compile(r'\b(?:завтра|недел\w*|послезавтра|выходн\w*|вчера|ночью|вечером|утром)\b',re.I)
CONTROL = re.compile(r'[\u00ad\u200b\u200c\u200d\u2060\ufeff]')


# A year is public in a calendar date, not just because it has four digits.
DATE = re.compile(r'\b(?:[1-9]|[12]\d|3[01]) (?:января|февраля|марта|апреля|мая|июня|июля|августа|'
                  r'сентября|октября|ноября|декабря) 20[0-9]{2}\b',re.I)
PRICE = re.compile(r'^(?:(?:слушай|ну|а|скажи|узнай|проверь|глянь|найди|какая|какие|сколько|сейчас|сегодня|'
                   r'примерно|в среднем|средняя|средние|на DATE(?: года)?)[, ]+)*(?:цена|цены|стоимость|стоит|стоят) (?:на )?(.+)$',re.I)


def price_query(text):
    date=DATE.search(text)
    match=PRICE.fullmatch(DATE.sub('DATE',text,count=1))
    if not match or match[1].casefold().startswith(('ли ','того ')):return None
    if DATE.search(text) and 'DATE' in match[1] and not match[1].endswith(('на DATE','на DATE года')):return None
    average=bool(re.search(r'\b(?:в среднем|средн(?:яя|ие))\b',text,re.I))
    item=re.sub(r' (?:сейчас|сегодня|в среднем|на DATE(?: года)?)$','',match[1],flags=re.I)
    item=re.sub(r'\bоператив(?:к[аиу]|ную память)\b','оперативная память',item,flags=re.I)
    item=re.sub(r'\b(\d{1,3}) *(?:гиг(?:а|ов)?|гб|gb)\b',r'\1 ГБ',item,flags=re.I)
    size=re.fullmatch(r'(\d{1,3} ГБ) (.+)',item,re.I)
    if size:item=size[2]+' '+size[1]
    item=re.sub(r'\bddr[2-6]\b',lambda m:m[0].upper(),item,flags=re.I)
    return ('средняя цена ' if average else 'цена ')+item+(' '+date[0] if date else '')


def automatic(db,query):
    endpoint=os.getenv('JARVIS_AUTO_SEARCH_ENDPOINT')
    return bool(endpoint and safe_query(query) and focus.get(db)['endpoint']==endpoint)


def safe_query(query):
    return bool(type(query) is str and query.strip() and public(query)
                and not re.search(r'[:!#%]|\b(?:заказ|инн|снилс|пин|номер|pin|email|телефон\w*)\b',query,re.I))


def public(text):
    # Ignore the dot only in a short standalone software version before a release question.
    checked=re.sub(r'^([a-z][a-z0-9+-]{1,20}) v?\d{1,2}\.\d{1,2} (release date|дата релиза)$',r'\1 version \2',text,flags=re.I)
    return (text.isprintable() and 1<=len(text.encode())<=512 and not interests.PRIVATE.search(DATE.sub('дата',checked))
            and not interests.LOCAL.search(text))


def question(text):
    """Return (query, city or None, required domain). An empty city requests clarification."""
    clean=' '.join(text.rstrip('?!., ').split())
    source=SOURCE.search(clean)
    host=source[1].lower() if source else ''
    if host in ('яндекс','яндексе','yandex'):host='yandex.ru'
    rest=clean if not source else ' '.join((clean[:source.start()]+' '+clean[source.end():]).split())
    rest=re.sub(r'^(?:привет|здравствуй(?:те)?|доброе утро|добрый (?:день|вечер))[,!. ]+','',rest,flags=re.I)
    rest=re.sub(r'^как (?:там )?(?=погод[ау])','',rest,flags=re.I)
    if WEATHER.match(rest) or re.fullmatch(r'(?:глянь|посмотри|узнай|проверь) в .+ погоду',rest,re.I):
        day=FORECAST.search(rest)
        if day:rest=re.sub(r'\b(?:на )?'+day[0]+r'\b',' ',rest,flags=re.I)
        if WHEN.search(rest):return rest,None,host
        city=re.sub(r'\b(?:ну|так|а|пожалуйста|погод[ау]|какая|какую|в интернете|в сети|сейчас|сегодня|посмотри|глянь|узнай|проверь|покажи|скажи|мне|в|во)\b',' ',rest,flags=re.I)
        city=' '.join(city.split())
    elif price:=price_query(rest):
        return price,None,host
    elif re.match(r'^(?:(?:узнай|проверь|глянь|посмотри|найди) )?(?:(?:какой )?курс (?:валют|доллара|евро|рубля|юаня|биткоина)\b|(?:часы работы|расписание рейсов) )',rest,re.I):
        return re.sub(r'^(?:узнай|проверь|глянь|посмотри|найди) ','',rest,flags=re.I),None,host
    elif match:=SEARCH.fullmatch(text.strip()):
        query=match[1] or ''
        if source and query:
            query=SOURCE.sub('',query).strip()
        return query,None,host
    else:return None
    return weather_query(city,host,day[0].lower() if day else 'сейчас')


def city_reply(text,host,period='сейчас'):
    # Free text is not evidence of a location. Keep a bare candidate local until reviewed.
    city=re.sub(r'^(?:в|во|город) ', '', ' '.join(text.split()),flags=re.I)
    if not CITY.fullmatch(city) or (' ' in city and not all(w[0].isupper() for w in city.split())):
        return None
    query=weather_query(city,host,period)
    return query if query[1] else None


def weather_query(city,host,period='сейчас'):
    if not CITY.fullmatch(city) or not public(city) or re.search(r'\b(?:здесь|улице|у меня|через|на|и)\b',city,re.I):
        return 'погода '+period,'',host
    if city.casefold() in {'питер','питере','санкт-петербурге'}:city='Санкт-Петербург'
    if city.casefold() in {'москву','москве','москва','москвы'}:city='Москва'
    return 'погода '+period+' '+city,city,host


def preview(db,request):
    query,city,host=request
    if city=='':return 'Укажи город для прогноза погоды'+(f' на {host}' if host else '')+'.',None
    if not public(query) or re.search(r'(^|\s)(?:!|:|site:)',query,re.I):return 'Укажите короткий публичный запрос без личных данных.',None
    if host:
        try:research.address('https://'+host+'/')
        except ValueError:return 'Не удалось проверить домен источника.',None
        host=host.removeprefix('www.')
        query+=' site:'+host
    if len(query.encode())>512:return 'Сократите запрос.',None
    prefs=focus.get(db)
    if not prefs['endpoint']:
        return f'Поиск не настроен. Запрос: «{query}». Укажите поисковик в разделе «Наблюдение».',None
    return (f"Искать «{query}» через {prefs['endpoint']}? Открою до трёх подходящих страниц. "
            'До 4 вызовов инструментов. Страницы читаются без передачи переписки.',('search',(query,city,host),prefs))


def words(text):
    return {word[:5] for word in re.findall(r'[^\W_]+',text.casefold().replace('ё','е'))
            if len(word)>=2 and word not in ('как','что','где','это','или','для','когда','сейчас','какой','какие','сколько')}


def place(city):
    # Match the whole name, not the five-letter search stem shared with nearby districts.
    name=city.casefold().replace('ё','е')
    forms={name}
    if name.endswith(('ово','ево','ино','ове','еве','ине')):
        forms.update((name[:-1]+'о',name[:-1]+'е'))
    elif name.endswith(('а','я','ь','е')):
        forms.update(name[:-1]+suffix for suffix in ('а','я','ь','е','и'))
        if name.endswith('е'):forms.add(name[:-1])
    elif name[-1] in 'бвгджзклмнпрстфхцчшщ':forms.add(name+'е')
    return re.compile(r'(?<![\w-])(?:'+'|'.join(map(re.escape,sorted(forms)))+r')(?![\w-])',re.I)


def ranked(hits,terms,host,city,*,prices=False):
    location=place(city) if city else None
    candidates=[]
    for hit in hits:
        domain=focus.publisher(hit['url'])
        if host and domain!=host and not domain.endswith('.'+host):continue
        title=hit['title']
        clean=re.sub(r'купить','',title,flags=re.I) if prices else title
        if focus.NOISE.search(clean) or len(hit['url'])>1024:continue
        overlap=terms & words(title)
        if location:
            if not location.search(title.casefold().replace('ё','е')) or not re.search(r'погод|температур|метео',title,re.I):continue
            current=bool(NOW.search(title))
            extended=WHEN.search(title) or re.search(r'\bна \d+ (?:дн|сут|час)|почасов',title,re.I)
            # Keep general city pages ahead of forecast-only pages, even with no 'now' in the title.
            score=(2 if current else 0 if extended else 1,)
        else:
            if not overlap:continue
            score=(len(overlap),bool(re.search('официальн|official',title,re.I)))
        candidates.append((score,hit))
    candidates.sort(key=lambda pair:pair[0],reverse=True)
    if location:
        # Reserve one independent city overview when several 'now' pages compete.
        overview=next((i for i,(score,_) in enumerate(candidates) if score==(1,)),0)
        if overview>1:candidates.insert(1,candidates.pop(overview))
    return focus.diverse([hit for _,hit in candidates])[:3]


def evidence(query):
    if re.search(r'часы работы|режим работы|opening hours',query,re.I):
        return re.compile(r'\b(?:[01]?\d|2[0-3]):[0-5]\d\b|\bс \d{1,2} до \d{1,2}\b|круглосуточно',re.I)
    if re.search(r'\bкурс\w* (?:доллар|евро|рубл|валют|юан|биткоин)',query,re.I):
        return re.compile(r'(?<![\d.])\d+(?:[.,]\d+)?\s*(?:₽|руб|RUB|USD|EUR|доллар)',re.I)
    if re.search(r'release date|дата (?:выхода|релиза)',query,re.I):
        return re.compile(r'\b(?:\d{4}-\d\d-\d\d|\d{1,2}[./]\d{1,2}[./]\d{4}|\d{1,2} [а-яa-z]{3,10} \d{4}|[a-z]{3,9} \d{1,2},? \d{4})\b',re.I)


VERSION = re.compile(r'\bv?(\d+(?:\.\d+)+)\b',re.I)
TEMP = re.compile(r'(?<!\d)[+−-]?\d{1,2}\s*°')
NOW = re.compile(r'сейчас|текущ|в данный момент',re.I)


READING = re.compile(r'([+−-]?\d{1,2}\s*°[CС]?)\s*(Ощущается как\s*[+−-]?\d{1,2}\s*°[CС]?)',re.I)
OBSERVED = re.compile(r'Сводка зафиксирована (\d{1,2}) мин(?:ут[уы]?)? назад \(в (?:[01]?\d|2[0-3]):[0-5]\d\)(?:, [\w ,.-]{1,160})?',re.I)


def station_card(article,location):
    # The city, readings and timestamp are separate blocks. Stop before the hourly table.
    title=' '.join(''.join(article.title).casefold().replace('ё','е').split())
    if not location.search(title) or not NOW.search(title):return ''
    blocks=[]
    for s in ''.join(article.parts).splitlines():
        line=' '.join(CONTROL.sub('',s).split())
        if line:blocks.append(line)
        if len(blocks)==48:break
    for i,line in enumerate(blocks):
        reading=READING.fullmatch(line)
        if not reading or i<3 or blocks[i-1].casefold()!='по часам':continue
        name=blocks[i-2]
        if not location.fullmatch(name.casefold().replace('ё','е')):continue
        if not any(s.casefold()==('погода в '+name).casefold() for s in blocks[max(0,i-8):i-2]):continue
        for detail in blocks[i+1:i+14]:
            if WHEN.search(detail) or re.search(r'прогноз|погода в|^\d\d?:\d\d',detail,re.I):break
            when=OBSERVED.fullmatch(detail)
            if when and int(when[1])<=60 and not focus.NOISE.search(detail):
                return f'{name}: {reading[1]}, {reading[2]}. {detail}'
    return ''


def passage(raw,mime,terms,city,needed=None,*,day=None,topic=''):
    location=place(city) if city else None
    if mime=='text/html':
        article=research.Article()
        try:article.feed(raw);article.close()
        except AssertionError:return ''
        if location and not day and (card:=station_card(article,location)):return card
        raw=''.join(article.parts)
    # Ranking tolerates partial overlap, but a quote must identify the requested subject.
    subject=terms-words('часы режим работы opening hours курс дата релиза выхода release date на') if needed else terms
    if needed and not subject:return ''
    dates=DATE.findall(topic.casefold())
    versions=VERSION.findall(price_evidence.DATE.sub('',topic))
    best='';score=0;heading=''
    for part in raw.splitlines():
        line=' '.join(CONTROL.sub('',part).split())
        if not line:continue
        previous,heading=heading,''
        if len(line)>1200 or not line.isprintable() or focus.NOISE.search(line):continue
        if '://' in line or 'www.' in line or re.search(r'капч|captcha|проверка браузера|access denied',line,re.I):continue
        present=words(line)
        if city:
            if day:
                # A current reading or tomorrow in a different town is not a forecast for this request.
                prefix=line.split('°',1)[0].casefold().replace('ё','е')
                if (TEMP.search(line) and location.search(prefix) and not NOW.search(prefix)
                        and WHEN.findall(prefix)==[day] and 'сегодня' not in prefix):return line
                continue
            # Join only a compact city heading and a current reading, never an arbitrary next paragraph.
            if previous and re.fullmatch(r'(?:сейчас\s*:?\s*)?[+−-]?\d{1,2}\s*°[CС]?(?:, [а-яё ]{2,32})?',line,re.I):
                line=previous+' '+line
                present=words(line)
            elif previous and not NOW.search(previous) and re.fullmatch(r'сейчас:?',line,re.I):
                heading=previous+' '+line
                continue
            if not location.search(line.casefold().replace('ё','е')):continue
            prefix=line.split('°',1)[0]
            if WHEN.search(prefix) or re.search(r'ощущается|точка росы|по прогнозу',prefix,re.I):continue
            if not TEMP.search(line):
                if len(line)<=100 and ('погод' in present or NOW.search(line)):heading=line
                continue
            if NOW.search(prefix) and len(line)<=1200:return line
            continue
        if needed and disputed(line):continue
        if needed and not needed.search(line):
            if len(line)<=140 and terms<=present:heading=line
            continue
        # Only a bare value can inherit the subject of the preceding heading.
        if previous and re.fullmatch(r'(?:с )?[\d:./, –—-]+(?:до [\d:]+|₽|руб\w*\.?|RUB)?|круглосуточно',line,re.I):
            line=previous+' '+line
            present=words(line)
        if not subject or not subject<=present or not 8<=len(line)<=1200:continue
        if dates and DATE.findall(line.casefold())!=dates:continue
        if versions and VERSION.findall(price_evidence.DATE.sub('',line))!=versions:continue
        overlap=len(terms & present)
        if overlap>score and (needed or present-terms or re.search(r'\d',DATE.sub('',line)) and not re.search(r'\d',topic)):
            best,score=line,overlap
    return best


def dated_range(topic,raw,mime):
    """Keep a dated distribution separate from a mean computed over individual offers."""
    day=DATE.search(topic)
    if not day:return None
    if mime=='text/html':
        page=research.Article()
        try:page.feed(raw);page.close()
        except AssertionError:return None
        raw=''.join(page.parts)
    item=DATE.sub('',topic)
    required=words(item)-{'средн','цена','стоит','на','стоим','время','года'}
    amount=r'\d{1,3}(?: \d{3}){0,2}|\d{1,9}'
    distribution=re.compile(r'На '+re.escape(day[0])+r' (?:года )?[—–-] от ('+amount+r') ₽ до ('+amount+
                            r') ₽; половина моделей дешевле ('+amount+r') ₽\.',re.I)
    previous=''
    for block in raw.splitlines():
        line=' '.join(block.split())
        if not line:continue
        if required and len(previous)<=160 and required<=words(previous):
            match=distribution.match(line)
            if match:
                low,high,mid=(int(x.replace(' ','')) for x in match.groups())
                if 0<low<=mid<=high:return match[0]
        previous=line
    return None


async def answer(core,db,request,prefs,*,standing=False,check=None):
    query,city,host=request
    topic=query.partition(' site:')[0]
    def current():
        require(focus.get(db)==prefs and (not standing or automatic(db,topic)),'stale_review')
    async def guarded(op,args):
        current()
        result=await core(op,args)
        current()
        return result
    async def active():
        require(not (await guarded('ctl.inbox',{}))['paused'],'watch_paused')
        require(await guarded('panel.online',{}),'local_only')
    async def search(text):
        await active()
        try:
            async with asyncio.timeout(18):
                hits=await research.search(guarded,{'endpoint':prefs['endpoint'],'query':text,'class':'public'},
                                           discover=True,general=True)
        except (ValueError,TimeoutError) as exc:
            if not isinstance(exc,TimeoutError) and str(exc)!='search_failed':raise
            return None
        await active()
        return hits
    terms=words(topic)
    needed=evidence(topic)
    if city is None and WEATHER.match(topic):
        # Agent proposals retain their reviewed query; infer only the local reading criteria.
        inferred=question(topic)
        if inferred:city=inferred[1] or None
    future=FORECAST.search(topic) if city else None
    prices=not city and price_evidence.requested(topic)
    offers=[]
    distribution=None
    hits=await search(query)
    if hits is None:return dict(outcome='search_failed',reply='Поисковик не ответил. Проверьте доступность обычного веб-поиска.')
    candidates=ranked(hits,terms,host,None if future else city,prices=prices)
    note=''
    if not candidates and not check and standing and needed and not host and not (city or prices):
        retry=source_check.alternate(topic)
        if retry and automatic(db,retry):
            hits=await search(retry)
            note=f'Уточнённый запрос: «{retry}».\n'
            if hits is None:return dict(outcome='search_failed',reply=note+'Поисковик не ответил.')
            # A second search takes one page slot. Keep the original evidence requirements.
            candidates=ranked(hits,terms,host,None)[:2]
    if not hits:return dict(outcome='search_empty',reply=note+'По этому запросу ничего не нашлось в веб-поиске.')
    read=False
    first=None
    attempted=set()
    for hit in candidates:
        url=hit['url']
        # Once we have a claim, use the remaining budget only on a fresh publisher.
        site=source_check.site(url)
        if first and site in attempted:continue
        attempted.add(site)
        await active()
        await research.charge(guarded)
        try:
            # Leave room for alternate sites within the agent’s 70-second tool deadline.
            async with asyncio.timeout(10):
                actual,mime,raw=await research.document(url,2*1024*1024)
            require(actual==url)
            read=True
        except (ValueError,OSError):continue
        await active()
        try:
            if check:
                # A candidate for owner review, not a verified answer or an automatic model observation.
                _,excerpt,_=research.extract(raw,mime,topic+' '+check)
                if not terms.intersection(words(excerpt)) or re.search(r'капч|captcha|проверка браузера|access denied',excerpt,re.I):continue
                return dict(outcome='excerpt',reply=excerpt,source=url)
            if prices:
                if not distribution and (summary:=dated_range(topic,raw,mime)):
                    distribution=f'{summary} Это порог для половины моделей, не средняя цена.\nИсточник: {url}'
                if any(focus.publisher(link)==focus.publisher(url) for _,link in offers):continue
                if price:=price_evidence.offer(topic,raw,mime):offers.append((price,url))
                continue
            result=None
            if (mime=='text/html' and not city and not needed and not DATE.search(topic)
                    and not VERSION.search(topic) and '<table' in raw.casefold()):
                value=table_evidence.measurement(raw,topic,focus.NOISE)
                if value:
                    name,label,number=value
                    result=dict(reply=f'По таблице: {name} — {label}: {number}\nИсточник: {url}',
                                fact=result_facts.measurement(name,label,number,url))
            if not result:
                quote=passage(raw,mime,terms,city,needed,topic=topic,day=future[0].lower() if future else None)
                if not quote:continue
                result=dict(reply=f'«{quote}»\nИсточник: {url}',claim=source_check.claim(quote,needed))
                if city:result['fact']=result_facts.temperature(city,future[0].lower() if future else 'сейчас',quote,url)
        except (ValueError,OSError):continue
        result['url']=url
        if first:
            comparison=source_check.compare(first,result)
            if comparison:
                comparison['reply']=note+comparison['reply']
                return comparison
        else:
            first=result
            if not (result.get('claim') or result.get('fact')) or (city and OBSERVED.search(quote)):break
    await active()
    if first:
        single=dict(outcome='evidence',reply=note+'Один источник. '+first['reply'])
        if first.get('fact'):single['fact']=first['fact']
        return single
    if candidates and not read:
        return dict(outcome='pages_unavailable',reply=note+'Не удалось прочитать выбранные страницы. Ответ подтвердить не получилось.')
    if prices and not check:
        sample=price_evidence.summary(topic,offers)
        if sample:
            total,count,reply,cards=sample
            return dict(outcome='evidence' if count>=2 else 'partial',reply=reply,prices=(total,count,cards))
        if distribution:return dict(outcome='partial',reply=distribution)
        return dict(outcome='unverified',reply='Не нашёл сопоставимых цен на страницах. Среднюю цену подтвердить не удалось.')
    return dict(outcome='unverified',reply=note+'Не удалось подтвердить ответ на страницах'+(f' {host}' if host else '')+'.')
