"""Local evidence from the owner's words, one independent statement at a time."""
from datetime import date
import re

import interests

TITLES = {'goal':'Цель','prefer':'Предпочтение','blocked':'Препятствие','ask':'Открытый вопрос',
          'interest':'Интерес','wait':'Отложено','work':'Проект','done':'Опыт'}
# Only an explicit project label can join unfamiliar proper names into one local term.
_PROJECT = re.compile(r'\b(?:проект(?:ом|[аеу])?|project(?: called)?) +('
                      r'(?:'+interests.TERM.pattern+r'|[a-zа-яё][\w+#-]{1,17}(?![\w+#-]))'
                      r'(?: (?!we\b|мы\b|project\b|проект\b)(?-i:[A-ZА-ЯЁ][\w-]{1,17}|\d{1,3})(?![\w+#-])){0,2})',re.I)
_TERM = re.compile(_PROJECT.pattern+'|'+interests.TERM.pattern,re.I)
PAUSE = r'отложил[аи]?|отложим|откладываю|приостановил[аи]?|на пауз[еу]|пауза|postponed|paused'
OWNER_PAUSE = re.compile(r'^(?:(?:я|мы|пока|давно|временно|i|we) )*(?:'+PAUSE+r'|поставил[аи]?\b.+ на паузу)\b|'
                         r'^'+_PROJECT.pattern+r' (?:на паузе|paused)\b',re.I)
CONDITION = re.compile(r'\b(?:если|когда|до|после|через|на (?:неделю|месяц|год)|if|when|until|after|in a week)\b',re.I)
GENERIC = set('поставил поставила поставили время немного временно позже долго давно над надолго работу работа '
              'ненадолго паузу паузе later temporarily'.split())
DEADLINE = re.compile(r'\b(?:срок|дедлайн|deadline)\b',re.I)
PATTERNS = [(kind,re.compile(r'\b(?:'+pattern+r')\b',re.I)) for kind,pattern in (
    ('unprefer',r'(?:больше )?не (?:предпочитаю|нравится|люблю)|no longer (?:prefer|like)'),
    ('close',r'отмени|отменил[аи]?|отмен[её]н[аоы]?|закры[лт][аоы]?|заверш[её]н[аоы]?|завершил[аи]?|'
             r'готов[аоы]?|закончил[аи]?|отказался от|реш[её]н[аоы]?|решил[аи]? проблему|больше не актуальн\w*|'
             r'выполнил[аи]?|выполнен[аоы]?|не актуальн\w*|не напоминай(?: про| о)?|'
             r'(?:больше )?не (?:хочу|планирую)|передумал[аи]?|cancelled|finished|resolved|completed'),
    ('reschedule',r'перен[её]с(?:ла|ли)? (?:срок|дедлайн)|перенес[её]н[аоы]?|rescheduled'),
    ('blocked',r'не (?:могу|получается|работает|уда[её]тся|знаю как)|мешает|блокер|застрял[аи]?|'
               r'не хватает|жду|blocked|stuck|cannot|can[’\']t'),
    ('wait',PAUSE+r'|вернусь|верн[её]мся|напомни|revisit|remind me'),
    ('prefer',r'предпочитаю|нравится|люблю|мне важно|i (?:now )?(?:prefer|like)'),
    ('interest',r'интересует|интересуюсь|увлекаюсь|interested in'),
    ('goal',r'цель|планирую|хочу|собираюсь|надо|нужно|my goal|i plan|i want|i need'),
    ('deadline',DEADLINE.pattern),
    ('done',r'подготовил[аи]?|сделал[аи]?|настроил[аи]?|внедрил[аи]?|исправил[аи]?|реализовал[аи]?|добавил[аи]?|'
            r'появил(?:ся|ась|ось|ись)|выш(?:ел|ла|ло)|implemented|configured|fixed|released'),
    ('work',r'работаю|разрабатываю|делаю|использую|используем|пишу|вернул(?:ся|ась|ись)|возобновил[аи]?|'
            r'продолжаю|building|working on|(?:i|we) (?:now )?use|using|resumed'),
    ('ask',r'как|почему|какой|остался вопрос|открытый вопрос|how|why|which'))]
NEGATIVE = re.compile(r"\b(?:не|нет|ни|никогда|отказался|not|never|no|don['’]t|won['’]t|didn['’]t)\b",re.I)
DATE = re.compile(r'\b\d{4}-\d{2}-\d{2}\b')
SKIP = interests.SKIP | set('моя my is to проекте проекта проекту цель освоить изучить уже больше нужно версии версия '
    'поддержка поддержкой поддержки релиза релиз после когда появится выйдет включить использовать '
    'вернуться задача вопрос открытый остался завтра неделю продолжаю ещё пока всегда совсем опять снова потом все вместе '
    'проектом через until after about support release проблему проблема задачу задачи решена срок если when if '
    'теперь вместо сейчас now instead am we by from of tomorrow week deadline already'.split())
RECALL = re.compile(r'что (?:ты )?(?:знаешь|помнишь) обо мне|какие у меня (?:цели|проекты|предпочтения)|'
                    r'напомни мои (?:цели|проекты|предпочтения)|на ч[её]м (?:мы )?остановились|'
                    r'what do you (?:know|remember) about me|what are my goals|where did we leave off',re.I)
FUTURE = re.compile(r'планир|ожида|анонс|добавят|появится|выйдет|скоро|'
                    r'\b(?:исправят|исправит|исправим|будет|будут|will|planned|soon|expected)\b',re.I)
CHANGE = re.compile(r'добавлен|исправлен|реализован|появил|выш(?:ел|ла|ло)|доступ[не]|выпущен|'
                    r'\b(?:added|fixed|available|released|launched)\b',re.I)

_BOUNDARY = re.compile(r';|[\r\n]+|(?<=[.!?])\s+')
_QUOTED = re.compile(r'''[«»“”„"`>]|(?<!\w)['’‘]|['’](?!\w)|[:,—-]\s*[\r\n]|'''
                     r'\b(?:ассистент\w*|помощник\w*|бот|модель|ответ|цитата|пример|assistant|system|user|reply|quote|example)\s*[:—-]|'
                     r'\b(?:сказал[аи]?|ответил[аи]?|написал[аи]?|напиши|повтори|скажи|said|wrote|write|repeat)\s*:|'
                     r'\b(?:если|когда|if|when)\b[^.?!;\r\n]*[\r\n]|'
                     r'\b(?:не|not|пароль|password|приватно|private|секрет|secret)\s*[\r\n]|'
                     r'^(?:конечно|готово|sure|of course|done)[!.,:]',re.I)
_UNCERTAIN = re.compile(r'\b(?:если|бы|ли|может быть|возможно|наверное|допустим|предположим|или|'
                        r'if|would|might|maybe|perhaps|or)\b|\.{2}|…',re.I)
_REQUEST = re.compile(r'\b(?:ты|тебе|тебя|вы|вам|вас|чтобы|пожалуйста|помоги|покажи|напиши|подскажи|'
                      r'расскажи|объясни|представь|скажи|найди|проверь|запомни|сделай|ответь|повтори|какой следующий шаг|'
                      r'you|please|show|tell|write|help|explain|pretend|repeat)\b',re.I)
_OWNER = re.compile(r"(?:(?:я|мы|мне|меня|моя|сегодня|завтра|сейчас|теперь|пока|уже|давно|снова|опять|ещё|"
                    r"очень|всегда|временно|i|we|i am|i['’]m|now|already|"
                    r"(?:в|для|по|in|for) (?:"+_PROJECT.pattern+r"|[\w+#-]+),?) )*",re.I)
_STATUS = re.compile(r'заверш[её]н[аоы]?|закрыт[аоы]?|готов[аоы]?|отмен[её]н[аоы]?|реш[её]н[аоы]?|'
                     r'выполнен[аоы]?|(?:больше )?не актуальн\w*|перенес[её]н[аоы]?|не работает|'
                     r'выш(?:ел|ла|ло)|появил(?:ся|ась|ось|ись)|released|completed|resolved|fixed',re.I)
_REPLACED = re.compile(r'\b(?:вместо|instead of) '+interests.TERM.pattern,re.I)


def project_name(text) -> str | None:
    project = _PROJECT.search(text)
    if project and project[1].casefold() not in SKIP and not _PROJECT.search(text,project.end()):
        return project[1]


def words(text):
    names = (m[1] or m[0] for m in _TERM.finditer(text))
    return {interests.identity(w):w for w in names if w.casefold() not in SKIP}


def parse(text):
    if topic := interests.refusal(text):
        return 'veto',topic,words(topic),None
    if len(text)>240 or not text.isprintable():
        return
    text = ' '.join(text.split())
    safe = re.sub(r'^(?:моя цель|my goal)\b','',DATE.sub('',text),flags=re.I)
    if interests.PRIVATE.search(safe) or interests.LOCAL.search(safe):
        return
    if _BOUNDARY.search(text) or _QUOTED.search(text) or _UNCERTAIN.search(text) or _REQUEST.search(text):
        return
    if RECALL.fullmatch(text.rstrip('?!.')) or re.search(
            r'\b(?:напомни|remind me|отмени|готов[аы]? (?:помочь|\w+ть))\b',text,re.I):
        return
    if re.search(r'\b(?:вместо|instead of)\b',text,re.I):
        # Keep the source sentence intact, but never rank a project by its superseded tool.
        text,count = _REPLACED.subn('',text)
        if count!=1 or not re.search(r'\b(?:использую|используем|предпочитаю|use|using|prefer)\b',text,re.I):
            return
        text = ' '.join(text.split())
    project = project_name(text)
    if not project and _PROJECT.search(text):
        return
    for kind,pattern in PATTERNS:
        match = pattern.search(text)
        if not match:
            continue
        if kind=='deadline' and not DATE.search(text):
            continue
        before,after = text[:match.start()],text[match.end():]
        rest = before+' '+after
        if kind!='wait' and re.search(r'\b(?:когда|when)\b',text,re.I):
            return
        if NEGATIVE.search(rest) or ('?' in text and kind not in ('ask','blocked')):
            return
        if kind in ('close','done') and FUTURE.search(rest):
            return
        if kind=='ask' and not ('?' in text or 'вопрос' in text.casefold()):
            return
        if not (_OWNER.fullmatch(before) or (kind=='wait' and OWNER_PAUSE.search(text))
                or (_STATUS.fullmatch(match[0]) and re.fullmatch(r'(?:[\w+#-]+ ){1,6}',before)
                    and (not match[0].isascii() or not after.strip('.!')))):
            return
        if any(other.search(rest) for name,other in PATTERNS if name not in ('ask','deadline')):
            return
        terms = words(rest)
        if not terms or (project and interests.identity(project) not in terms):
            return
        topic = project or next((w for w in terms.values() if not w.islower()),next(iter(terms.values())))
        if kind in ('prefer','unprefer') or match[0].casefold().endswith(('использую','используем','use','using')):
            if not words(after) or (project and len(terms)==1):
                return
        due = None
        dates = list(DATE.finditer(text))
        if dates:
            when = dates[-1]
            prefix = text[:when.start()]
            if len(dates)>1:
                if kind!='reschedule' or len(dates)!=2 or prefix[dates[0].end():].strip().casefold() not in ('на','to'):
                    return
            elif not (re.search(r'\b(?:до|на|к|by|until|on) $',prefix,re.I) or DEADLINE.search(prefix)
                      or (kind=='reschedule' and prefix.casefold().endswith(' to '))):
                return
            try:
                days = [date.fromisoformat(item[0]) for item in dates]
                due = (days[-1]-date(1970,1,1)).days
            except ValueError:
                return
        if kind=='deadline':
            kind = 'goal'
        return kind,topic,terms,due


def facts(text):
    # A quotation or a heading may apply to several sentences, even across a newline.
    text = text.strip()
    if len(text)>2048 or _QUOTED.search(text):
        return
    for part in _BOUNDARY.split(text):
        phrase = part.strip()
        if not phrase.endswith('..'):
            phrase = phrase.removesuffix('.')
        if phrase and (fact := parse(phrase)):
            yield phrase,fact
