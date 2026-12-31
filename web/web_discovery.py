"""One reviewed search, then bounded public reads. No model sees queries or page contents."""
import asyncio
import re

import focus
import interests
import research
from extensions import require


SEARCH = re.compile(r'(?:(?:ну|так) )?(?:найди|поищи|посмотри|глянь|проверь|узнай|покажи) '
                    r'(?:(?:мне )?(?:в интернете|в сети|в инете|онлайн)|(?:на (?:яндексе|[a-z0-9.-]+\.[a-z]+)))'
                    r'(?:[: ]+(.+))?',re.I|re.S)
SOURCE = re.compile(r'(?<!\S)(?:через|на|с сайта) (яндекс(?:е)?|yandex|wttr\.in|[a-z0-9.-]+\.[a-z]{2,})(?= |$)',re.I)
WEATHER = re.compile(r'^(?:(?:так|ну|а|пожалуйста|глянь|узнай|посмотри|проверь|покажи|скажи|мне|какая|какую|сейчас|сегодня|в интернете|в сети) )*погод[ау](?: |$)',re.I)
CITY = re.compile(r'[а-яёa-z]{2,30}(?:[ -][а-яёa-z]{1,25}){0,3}',re.I)
WHEN = re.compile(r'\b(?:завтра|недел\w*|послезавтра|выходн\w*|вчера|ночью|вечером|утром)\b',re.I)
CONTROL = re.compile(r'[\u00ad\u200b\u200c\u200d\u2060\ufeff]')


def public(text):
    return (text.isprintable() and 1<=len(text.encode())<=512 and not interests.PRIVATE.search(text)
            and not interests.LOCAL.search(text))


def question(text,follow=None):
    """Return (query, city or None, required domain). An empty city requests clarification."""
    clean=' '.join(text.rstrip('?!., ').split())
    source=SOURCE.search(clean)
    host=source[1].lower() if source else ''
    if host in ('яндекс','яндексе','yandex'):host='yandex.ru'
    rest=clean if not source else ' '.join((clean[:source.start()]+' '+clean[source.end():]).split())
    if WEATHER.match(rest):
        if WHEN.search(rest):return rest,None,host
        city=re.sub(r'\b(?:ну|так|а|пожалуйста|погод[ау]|какая|какую|в интернете|в сети|сейчас|сегодня|посмотри|глянь|узнай|проверь|покажи|скажи|мне|в|во)\b',' ',rest,flags=re.I)
        city=' '.join(city.split())
    elif re.match(r'^(?:(?:узнай|проверь|глянь|посмотри|найди) )?(?:(?:какой )?курс (?:валют|доллара|евро|рубля|юаня|биткоина)\b|(?:сколько стоит|часы работы|расписание рейсов) )',rest,re.I):
        return re.sub(r'^(?:узнай|проверь|глянь|посмотри|найди) ','',rest,flags=re.I),None,host
    elif match:=SEARCH.fullmatch(text.strip()):
        query=match[1] or ''
        if source and query:
            query=SOURCE.sub('',query).strip()
        return query,None,host
    elif follow is not None and not source and CITY.fullmatch(clean) and clean.casefold() not in ('нет','отмена','стоп','да','спасибо'):
        city,host=re.sub('^(?:в|во) ','',clean,flags=re.I),follow
    else:return None
    if not CITY.fullmatch(city) or not public(city) or re.search(r'\b(?:здесь|улице|у меня|через|на|и)\b',city,re.I):
        return '','',host
    if city.casefold() in {'москву','москве','москва','москвы'}:city='Москва'
    return 'погода сейчас '+city,city,host


def preview(db,request):
    query,city,host=request
    if city=='':return 'Укажи город для текущей погоды'+(f' на {host}' if host else '')+'.',None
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


def ranked(hits,terms,host,city):
    candidates=[]
    for hit in hits:
        domain=focus.publisher(hit['url'])
        if host and domain!=host and not domain.endswith('.'+host):continue
        title=hit['title']
        if focus.NOISE.search(title) or len(hit['url'])>1024:continue
        overlap=terms & words(title)
        if not overlap or (city and not words(city).issubset(overlap)):continue
        score=(len(overlap),bool(city and re.search(r'сейчас|сегодня',title,re.I)),bool(re.search('официальн|official',title,re.I)))
        candidates.append((score,hit))
    ordered=[hit for _,hit in sorted(candidates,key=lambda pair:pair[0],reverse=True)]
    return focus.diverse(ordered)[:3]


def passage(raw,mime,terms,city):
    if mime=='text/html':
        article=research.Article()
        try:article.feed(raw);article.close()
        except AssertionError:return ''
        raw=''.join(article.parts)
    best='';score=0
    for part in raw.splitlines():
        line=' '.join(CONTROL.sub('',part).split())
        if not 8<=len(line)<=1200 or not line.isprintable() or focus.NOISE.search(line):continue
        if '://' in line or 'www.' in line or re.search(r'капч|captcha|проверка браузера|access denied',line,re.I):continue
        present=words(line)
        if city:
            if not words(city)<=present or not re.search(r'сейчас|текущ|в данный момент',line,re.I):continue
            if not re.search(r'(?<!\d)[+−-]?\d{1,2}\s*°',line) or WHEN.search(line.split('°',1)[0]):continue
        overlap=len(terms & present)
        if overlap>=min(2,len(terms)) and overlap>score and (present-terms or re.search(r'\d',line)):
            best,score=line,overlap
    return best


async def answer(core,db,request,prefs):
    query,city,host=request
    def current():require(focus.get(db)==prefs,'stale_review')
    async def guarded(op,args):
        current()
        result=await core(op,args)
        current()
        return result
    async def active():
        require(not (await guarded('ctl.inbox',{}))['paused'],'watch_paused')
        require(await guarded('panel.online',{}),'local_only')
    await active()
    try:
        hits=await research.search(guarded,{'endpoint':prefs['endpoint'],'query':query,'class':'public'},discover=True,general=True)
    except ValueError as exc:
        if str(exc)!='search_failed':raise
        return 'Поисковик не ответил. Проверьте доступность обычного веб-поиска.'
    await active()
    if not hits:return 'По этому запросу ничего не нашлось в веб-поиске.'
    terms=words(query.partition(' site:')[0])
    for hit in ranked(hits,terms,host,city):
        url=hit['url']
        await active()
        await research.charge(guarded)
        try:
            # Leave room for alternate sites within the agent’s 70-second tool deadline.
            async with asyncio.timeout(10):
                actual,mime,raw=await research.document(url,2*1024*1024)
            require(actual==url)
            quote=passage(raw,mime,terms,city)
        except (ValueError,OSError):continue
        await active()
        if quote:return f'«{quote}»\nИсточник: {url}'
    await active()
    return 'Не удалось подтвердить ответ на страницах'+(f' {host}' if host else '')+'.'
