import {jobTime} from './agent.js';

function pageURL(value){
  if(!/^https:\/\/[^/@]+(?:\/|$)/i.test(value)||/[?#\\\s\x00-\x1f\x7f\u202a-\u202e\u2066-\u2069]/.test(value))return;
  try{return new URL(value)}catch{return}
}

export async function renderResearch(view,ui,goal=''){
  const {api,el,row,div,stack,panel,button,field,input,select,h,muted,toast,go,explain,config}=ui;
  if(!config?.configured||config.blocked||!config.allow_public||config.kind!=='local'){
    view.append(panel(h('Подключите локальную модель'),muted('Для сравнения страниц разрешите передачу публичных сообщений.'),
      row(button('Настроить модель',()=>go('models'),'primary'))));
    return;
  }
  const root=el('fieldset',{className:'agent research',ariaLabel:'Исследование'});
  const bytes=text=>new TextEncoder().encode(text).length;
  const check=(box,label)=>el('label',{className:'check'},box,label);
  const question=el('textarea',{id:'research-goal',value:goal,rows:2,autocomplete:'off',placeholder:'Что нужно выяснить?'});
  const manual=el('textarea',{id:'research-urls',rows:3,spellcheck:false,autocomplete:'off',
    placeholder:'https://museum.example/events\nhttps://city.example/calendar'});
  const endpoint=input('research-endpoint','url'),query=input('research-query');
  endpoint.placeholder='https://search.example/search';
  const allow=input('research-search-consent','checkbox'),recipient=el('span');
  const find=button('Найти страницы',search);find.id='research-find';
  const results=el('div',{id:'research-results',className:'stack',ariaLive:'polite'});
  const searchForm=el('details',{id:'research-search'},el('summary',{},'Найти через SearXNG · необязательно'),
    stack(field('HTTPS-адрес SearXNG с путём /search',endpoint),field('Отдельный публичный запрос · до 512 байт UTF-8',query),
      check(allow,recipient),row(find)));
  const tier=select('research-tier',Object.fromEntries(['t1','t2','t3'].map(t=>[t,`${t.toUpperCase()} · ${config.models[t]}`])));
  tier.value='t2';
  const limit=input('research-output','number',Math.min(1024,config.max_output));
  limit.min=1;limit.max=config.max_output;
  const pages=stack(),target=muted(''),count=el('strong',{ariaLive:'polite'});
  let browser;
  try{
    if((await api('ext.list')).browser)browser=el('input',{id:'research-browser',type:'checkbox',autocomplete:'off'});
  }catch(e){if(view.isConnected)toast(explain(e))}
  const consent=input('research-consent','checkbox');
  const launch=button('Запустить исследование',start,'primary');launch.id='research-launch';
  const review=panel(h('Сравнение'),count,pages,row(field('Локальная модель',tier),field('Токенов на ответ',limit)),target,
    muted('Каждая попытка чтения — один вызов инструмента Core. Модель сравнит страницы за один запрос. Для исправления ответа возможен ещё один.'),
    browser&&check(browser,'Разрешаю Kitesurf выполнить встроенный JavaScript на выбранных страницах только для этого задания (необязательно).'),
    check(consent,'Данные публичны. Разрешаю запросить эти страницы, передать данные модели, сохранить задание и результаты на сервере и продолжить работу после выхода.'),
    row(launch));
  review.id='research-review';
  root.append(panel(h('Вопрос и источники'),field('Публичный вопрос · до 2048 байт UTF-8',question),
    field('Адреса страниц · по одному в строке',manual),
    muted('Укажите 2–5 разных HTTPS-адресов без логина, пароля, параметров и #. Можно выбрать страницы из поиска.'),
    searchForm,results),review);
  view.append(root);

  function urls(){
    const selected=Array.from(results.querySelectorAll('input:checked'),box=>box.value);
    return selected.concat(manual.value.split('\n').map(line=>line.trim()).filter(Boolean));
  }
  function reset(changed){
    if(browser&&changed!==browser)browser.checked=false;
    allow.checked=consent.checked=false;
    find.disabled=launch.disabled=true;
    const address=endpoint.value.trim();
    const valid=pageURL(address)?.pathname.endsWith('/search');
    const over=bytes(query.value)>512;
    allow.disabled=!valid||!query.value.trim()||over;
    recipient.textContent=!valid?'Укажите HTTPS-адрес, который заканчивается на /search.':over?
      'Сократите запрос до 512 байт UTF-8.':`Разрешаю один раз отправить только поисковый запрос на ${address}. Это один вызов инструмента Core.`;
    const list=urls(),keys=list.map(url=>pageURL(url)?.href);
    const issue=keys.includes(undefined)?'Проверьте HTTPS-адреса страниц.':new Set(keys).size!==list.length?'Уберите повторяющиеся адреса.':
      list.length>5?'Оставьте не более пяти страниц.':bytes(question.value)>2048?'Сократите вопрос до 2048 байт UTF-8.':
      !limit.validity.valid?`Укажите от 1 до ${config.max_output} токенов.`:'';
    count.textContent=issue||`Страниц: ${list.length} из 5 · минимум 2`;
    count.className=issue?'warn':'accent';
    pages.replaceChildren(...list.slice(0,5).map((url,i)=>el('bdi',{dir:'ltr'},`[${i+1}] ${url}`)));
    target.textContent=`Сайты получат запросы страниц без вашего вопроса. Вопрос и данные прочитанных страниц получит модель ${config.models[tier.value]} на ${config.base_url}.`;
    consent.disabled=!!issue||list.length<2||!question.value.trim();
  }
  root.oninput=({target})=>{
    if(target===allow){consent.checked=false;launch.disabled=true;return}
    if(target===consent){allow.checked=false;find.disabled=true;return}
    if(target===endpoint||target===query)results.replaceChildren();
    reset(target);
  };
  allow.onchange=()=>find.disabled=!allow.checked;
  consent.onchange=()=>launch.disabled=!consent.checked;
  reset();

  async function search(){
    if(allow.disabled||!allow.checked||root.disabled)return;
    results.replaceChildren(muted('Идёт поиск…'));
    reset();root.disabled=true;
    try{
      const rows=await api('jobs.search',{endpoint:endpoint.value.trim(),query:query.value,class:'public'});
      results.replaceChildren(muted(rows.length?'Выберите страницы. В отчёт попадут цитаты со страниц, а не из поисковой выдачи.':'Подходящих страниц не найдено.'));
      for(const {url,title} of rows){
        const box=el('input',{type:'checkbox',value:url,autocomplete:'off',disabled:!pageURL(url)});
        results.append(check(box,stack(el('bdi',{},title),el('bdi',{dir:'ltr',className:'muted'},url))));
      }
    }catch(e){results.replaceChildren(div('failure',explain(e)))}
    finally{root.disabled=false}
  }
  async function start(){
    if(consent.disabled||!consent.checked||root.disabled||!limit.reportValidity())return;
    const destination={kind:'local',model:config.models[tier.value],base_url:config.base_url};
    const request={goal:question.value,urls:urls(),class:'public',tier:tier.value,max_output:limit.valueAsNumber,destination,background:true};
    if(browser?.checked)request.browser=true;
    reset();root.disabled=true;
    try{
      const rows=await api('jobs.research',request);
      if(view.isConnected)go('jobs',rows[0].id);
    }catch(e){if(view.isConnected)toast(e.message==='disabled'?'Kitesurf недоступен. Проверьте модуль или запустите без JavaScript.':explain(e))}
    finally{root.disabled=false}
  }
}

export function researchReport({el,div,stack,panel,h,muted},{urls,sources,stage,status,findings=[]}){
  const active=status==='running'||status==='queued';
  const stages={read:'Чтение страниц',compare:'Сравнение источников',repair:'Исправление ответа',done:'Результаты исследования'};
  const kinds={single:'Один источник',agreement:'Источники согласны',conflict:'Расхождение'};
  const report=panel(el('h2',{ariaLive:'polite'},active||status==='done'?stages[stage]:'Исследование прервано'));
  report.id='research-report';
  const records=new Map(sources.map(source=>[source.id,source]));
  const origin=source=>source.rendered?' · Kitesurf':source.rendered===false?' · Без JavaScript':'';
  for(const {kind,text,refs} of findings){
    const finding=stack(el('h3',{className:kind==='conflict'?'warn':'accent'},kinds[kind]),div('agent-text',text));
    for(const {id,quote} of refs){
      const source=records.get(id);
      finding.append(el('blockquote',{},muted(`[${id}] ${source.title||source.url}${origin(source)}`),div('agent-text',quote)));
    }
    report.append(finding);
  }
  if(findings.length)report.append(muted('Выводы основаны только на прочитанных фрагментах. Сверьте цитаты и контекст на страницах источников.'));
  const read=sources.filter(s=>!s.error).length;
  report.append(h(`Прочитано страниц: ${read} из ${urls.length}`));
  for(const [index,url] of urls.entries()){
    const id=index+1,source=records.get(id);
    if(!source){
      report.append(stack(muted(`[${id}] ${active?'Ожидает чтения':'Не прочитано'}`),el('bdi',{dir:'ltr'},url)));
      continue;
    }
    const state=source.error?'Не удалось прочитать':source.clipped?'Прочитано частично':'Прочитано';
    const link=!source.error&&source.url===url&&pageURL(source.url)?el('a',{href:source.url,target:'_blank',rel:'noopener noreferrer',dir:'ltr'},source.url):url;
    report.append(div('stack rule',el('strong',{},`[${id}] ${source.title||'Страница'}`),link,
      el('small',{className:source.error||source.clipped?'warn':''},`${state}${origin(source)} · ${jobTime(source.at)}`),
      source.error?null:el('details',{},el('summary',{},'Фрагмент страницы'),div('agent-text',source.excerpt))));
  }
  return report;
}
