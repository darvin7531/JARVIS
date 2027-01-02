"""Owner-facing digest text. The original findings remain the evidence and dedup keys."""
import re
from collections import Counter


COMMIT = re.compile(r'^(fix|feat|perf|test|tests|refactor|docs|ci|build|chore|style|revert)(?:\([^)]+\))?!?:\s*\S',re.I)
KINDS = {'fix':'исправления','feat':'новые функции','perf':'оптимизация','test':'тесты',
         'refactor':'перестройка кода','docs':'документация','ci':'автоматические проверки',
         'build':'сборка','chore':'обслуживание','style':'оформление','revert':'откат изменений'}
TOPICS = [(re.compile(pattern,re.I),label) for pattern,label in (
    (r'compact(?:ion|ed|ing)|compress(?:ion|ed)', 'сжатие контекста'),
    (r'overflow|context (?:limit|window)', 'переполнение контекста'),
    (r'session[_ -]?id', 'идентификаторы сессий'),(r'persist|stor(?:age|e)|database', 'сохранение данных'),
    (r'\block(?:s|ing)?\b|contention', 'блокировки'),(r'multimodal|image', 'сообщения с изображениями'),
    (r'duplicat', 'дублирование данных'),(r'watchdog|stall', 'зависания'),
    (r'\bmemory\b', 'память'),(r'security|vulnerab', 'безопасность'),
    (r'auth(?:entication|orization)?\b|login', 'вход в систему'),(r'\bsearch\b', 'поиск'),
    (r'\bnetwork|\bconnection', 'сетевые подключения'),(r'\btimeout', 'тайм-ауты'))]


def subjects(lines):
    return ', '.join(label for pattern,label in TOPICS if any(pattern.search(line) for line in lines))


def page(url,items):
    raw='\n\n'.join(item['text'] for item in items)
    commits=[]
    parts=[]
    for item in items:
        title,separator,detail=item['text'].partition('\n')
        match=COMMIT.match(title)
        if item.get('ru'):
            parts.append('Перевод: '+item['ru']+separator+detail)
        elif match and not re.search('[а-яё]',title,re.I):
            commits.append(('test' if match[1].lower()=='tests' else match[1].lower(),title))
            if detail:parts.append(detail)
        elif len(re.findall(r'[A-Za-z]{2,}',title))>=6 and not re.search('[а-яё]{3}',title,re.I):
            topics=subjects([title])
            hint='Темы заголовка: '+topics+'.' if topics else 'Новость на английском языке.'
            parts.append(hint+' Перевод недоступен. Оригинал — в панели и по ссылке.'+separator+detail)
        else:
            parts.append(item['text'])
    if commits:
        counts=Counter(kind for kind,_ in commits)
        lines=['Изменения в коде: '+', '.join(f'{KINDS[k]} — {n}' for k,n in counts.items())+'.']
        for kind in counts:
            labels=subjects([t for k,t in commits if k==kind])
            if labels:lines.append(KINDS[kind].capitalize()+': '+labels+'.')
        parts.insert(0,'\n'.join(lines))
    body='\n\n'.join(parts)
    if body==raw:return dict(url=url,text=raw)
    return dict(url=url,text=raw,display=body)
