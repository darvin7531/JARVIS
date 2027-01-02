"""Local operations on bounded, sourced measurements. Page prose is never a query."""
from decimal import Decimal
import re


REQUEST=re.compile(r'(?:а )?(?:(?:где|что|кто|какой вариант) (теплее|холоднее|выше|ниже|больше|меньше)|'
                   r'сравни(?: их| оба варианта| результаты| значения| температуру| температуры)?|'
                   r'(?:покажи |напомни |обнови |перепроверь )?(?:источник )?'
                   r'(первый|второй|первого|второго)(?: вариант[а]?| результат[а]?)?)',re.I)
MISSING='Нужны два сопоставимых результата: один показатель, одинаковые единицы и период. Что сравнить?'


def temperature(city,period,line,url):
    # Do not silently choose one end of a range or a feels-like reading.
    air=re.split(r'ощущается как',line,flags=re.I)[0].strip()
    if air.count('°')!=1 or re.search(r'\b(?:от|до|ночью|днём|днем|утром|вечером)\b|\d\s*[-–—…]\s*[+−-]?\d',air,re.I):return None
    reading=re.search(r'(?<![\d.,+−-])([+−-]?\d{1,2}(?:[.,]\d)?)\s*°(?:[CС]\b|(?!\s*[a-zа-я]))',air,re.I)
    if not reading:return None
    # Keep the query untouched. Only reuse a preposition when the source confirms that form.
    locative={'москва':'Москве','санкт-петербург':'Санкт-Петербурге','казань':'Казани','казани':'Казани'}.get(city.casefold())
    if not locative and re.search(r'\bв '+re.escape(city)+r'\b',air,re.I):locative=city
    return dict(name='В '+locative if locative else city,field='Температура',period=period,
                unit='°C',value=reading[1],url=url,city=city)


def measurement(name,label,raw,url):
    field,_,unit=label.partition(',')
    value=re.fullmatch(r'([+−-]?\d{1,9}(?:[.,]\d{1,6})?) *(.*)',raw)
    if not value or not field.strip():return None
    unit=unit.strip()
    if unit and value[2] and unit!=value[2]:return None
    unit=unit or value[2]
    if not re.fullmatch(r'[%°a-zA-Zа-яА-Я/²³]{1,10}',unit):return None
    return dict(name=name,field=field.strip(),period='',unit=unit,value=value[1],url=url,city=None)


def compatible(a,b):
    return (a['field'].casefold()==b['field'].casefold() and a['unit']==b['unit'] and
            a['period']==b['period'] and bool(a['city'])==bool(b['city']))


def add(previous,fact):
    if not previous or not compatible(previous[-1],fact):return [fact]
    for i,old in enumerate(previous):
        if old['query']==fact['query'] or old['name'].casefold()==fact['name'].casefold():
            previous[i]=fact
            return previous
    return [previous[-1],fact]


def describe(fact):
    if fact['city']:
        return f"{fact['name']} {fact['period']}: {fact['value']} {fact['unit']}\n{fact['url']}"
    label=fact['field'].lower()
    return f"{fact['name']} — {label}: {fact['value']} {fact['unit']}\n{fact['url']}"


def resolve(facts,match,host):
    if len(facts)!=2:return 'comparison',MISSING
    first,second=facts
    if match[2]:
        item=facts[int(match[2].casefold().startswith('втор'))]
        if match[0].casefold().startswith(('обнови ','перепроверь ','а обнови ','а перепроверь ')):
            return 'search',(item['query'],item['city'],host)
        return 'comparison',describe(item)
    metric=(match[1] or ('теплее' if first['city'] else 'больше')).casefold()
    if (metric in ('теплее','холоднее') or 'температур' in match[0].casefold()) and not first['city']:
        return 'comparison',MISSING
    if metric in ('выше','ниже') and not first['city'] and first['field'].casefold()!='высота':
        return 'comparison','Уточните показатель или скажите «Сравни их».'
    a,b=(Decimal(f['value'].replace('−','-').replace(',','.')) for f in facts)
    if a==b:verdict='Значения одинаковые.'
    else:
        lower=metric in ('холоднее','ниже','меньше')
        winner=first if (a<b)==lower else second
        delta=format(abs(a-b).normalize(),'f').replace('.',',')
        unit='п. п.' if first['unit']=='%' else first['unit']
        if winner['city'] and winner['name'].startswith('В '):
            verdict=f"{winner['name']} {metric} на {delta} {unit}."
        else:verdict=f"{metric.capitalize()}: {winner['name']} (на {delta} {unit})."
    return 'comparison','\n'.join([verdict,describe(first),describe(second)])
