import {resumePanel} from './jobs.js';
import {agentError,agentPanels,labels} from './agent.js';

function pageURL(value){
  if(!/^https:\/\/[^/@]+(?:\/|$)/i.test(value)||/[?#\\]|[^!-~]/.test(value))return;
  try{
    const url=new URL(value);
    if(!url.port&&/\.[a-z]+$/i.test(url.hostname))return url;
  }catch{return}
}

export function proposal(ui,area,draft,onStart){
  const {api,el,row,div,stack,panel,button,field,h,muted,explain}=ui;
  const {plan,roles,guide,tools,destination}=draft;
  const web=!!(draft.query||draft.urls.length);
  const check=(box,label)=>el('label',{className:'check'},box,label);
  const checkbox=className=>el('input',{className,type:'checkbox',autocomplete:'off'});
  const root=el('fieldset',{className:'agent assistant-proposal',ariaLabel:'Предложенный план'});
  const card=panel(h(el('bdi',{},plan)),muted(`Локальная модель: ${destination.model} · ${destination.base_url}`));
  for(const {role,task,model} of roles){
    card.append(div('agent-text',el('strong',{},role),` · ${model}\n${task}`));
  }
  if(guide)card.append(muted('Инструкция: '+guide));
  if(tools.length)card.append(muted('Каждый вызов потребует подтверждения: '+tools.join(', ')));
  const consent=checkbox('assistant-consent');
  const launch=button('Запустить план',start,'primary assistant-start');
  const cancel=button('Отменить',()=>area.replaceChildren(muted('План отменён.')),'ghost');
  const error=el('div',{className:'failure',role:'alert',hidden:true});
  let urls=[];
  function reset(){
    consent.checked=false;launch.disabled=true;error.hidden=true;
  }
  reset();
  consent.onchange=()=>launch.disabled=!consent.checked;
  if(web){
    const manual=el('textarea',{className:'assistant-urls',value:draft.urls.join('\n'),rows:2,dir:'ltr',
      autocomplete:'off',spellcheck:false,placeholder:'Вставьте адреса, если не используете поиск'});
    const query=el('input',{className:'assistant-query',value:draft.query,autocomplete:'off'});
    const endpoint=el('input',{className:'assistant-endpoint',type:'url',dir:'ltr',autocomplete:'off',placeholder:'https://search.example/search'});
    const allow=checkbox('assistant-allow'),recipient=el('span');
    const find=button('Найти страницы',search,'assistant-find');
    const hits=el('div',{className:'stack assistant-results',ariaLive:'polite'});
    const count=el('strong',{ariaLive:'polite'}),selected=div('stack assistant-selected');
    const searchForm=el('details',{open:!!draft.query},el('summary',{},'Поиск через SearXNG · необязательно'),
      stack(row(field('Публичный запрос',query),field('HTTPS-адрес SearXNG · /search',endpoint)),
        check(allow,recipient),row(find)));
    card.append(div('stack rule',searchForm,hits,field('HTTPS-ссылки вручную · по одной в строке',manual),count,selected));
    function update(){
      reset();allow.checked=false;find.disabled=true;
      const address=endpoint.value.trim();
      const valid=pageURL(address)?.pathname.endsWith('/search');
      const over=new TextEncoder().encode(query.value).length>512;
      allow.disabled=!valid||!query.value.trim()||over;
      recipient.textContent=!valid?'Укажите адрес доверенного сервера с окончанием /search.':over?
        'Сократите запрос до 512 байт UTF-8.':`Разрешаю отправить только запрос на ${address} (1 вызов Core). Сервер может переслать его другим поисковикам.`;
      urls=Array.from(hits.querySelectorAll('input:checked'),box=>box.value)
        .concat(manual.value.split('\n').map(line=>line.trim()).filter(Boolean));
      const keys=urls.map(value=>pageURL(value)?.href);
      const issue=keys.includes(undefined)?'Нужны HTTPS-ссылки без логина, пароля, параметров и #.':
        new Set(keys).size!==urls.length?'Уберите повторяющиеся ссылки.':urls.length>5?'Оставьте не более пяти страниц.':'';
      count.textContent=issue||`Выбрано страниц: ${urls.length} · нужно от 2 до 5`;
      count.className=issue?'warn':'accent';
      selected.replaceChildren(...urls.slice(0,5).map((url,i)=>el('bdi',{dir:'ltr'},`[${i+1}] ${url}`)));
      consent.disabled=!!issue||urls.length<2;
    }
    query.oninput=endpoint.oninput=()=>{hits.replaceChildren();update()};
    hits.oninput=manual.oninput=update;
    allow.onchange=()=>{reset();find.disabled=!allow.checked};
    consent.oninput=()=>{allow.checked=false;find.disabled=true};
    update();
    async function search(){
      if(root.disabled||!allow.checked||allow.disabled)return;
      hits.replaceChildren(muted('Идёт поиск…'));
      update();root.disabled=true;
      try{
        const rows=await api('jobs.search',{class:'public',endpoint:endpoint.value.trim(),query:query.value});
        if(rows.length)searchForm.open=false;
        hits.replaceChildren(muted(rows.length?'Отметьте страницы для чтения.':'Подходящих страниц нет.'));
        for(const {url,title} of rows){
          const box=el('input',{type:'checkbox',value:url,autocomplete:'off',disabled:!pageURL(url)});
          hits.append(check(box,stack(el('bdi',{},title),el('bdi',{className:'muted',dir:'ltr'},url))));
        }
      }catch(e){hits.replaceChildren(div('failure',explain(e)))}
      finally{root.disabled=false}
    }
  }
  const pages=web?'прочитать выбранные страницы (по одному вызову Core), передать фрагменты локальной модели и ':'';
  card.append(check(consent,`Данные публичны. Разрешаю ${pages}выполнить план в фоне даже после выхода. Задание и результаты сохранятся на сервере.`),
    error,row(launch,cancel));
  root.append(card);area.append(root);
  async function start(){
    if(root.disabled||consent.disabled||!consent.checked)return;
    reset();root.disabled=true;
    try{await onStart(urls)}
    catch(e){
      error.textContent=explain(e);error.hidden=false;
      if(e.message!=='busy'){
        // A launch ticket is consumed before the server validates the plan.
        error.append(' Проверьте очередь. Если задания нет, отправьте сообщение заново.');
        for(const control of root.elements)control.disabled=true;
        cancel.disabled=false;cancel.textContent='Закрыть';
        cancel.onclick=()=>area.replaceChildren(muted('Предложение закрыто.'));
      }
    }finally{root.disabled=false}
  }
}

export function monitor(ui,area,ids,onFinish){
  const {api,el,div,row,stack,button,toast,go,explain}=ui;
  const slots=ids.map(()=>stack());
  const progress=el('div',{role:'status',className:'muted'},'Проверяю очередь…');
  const error=el('div',{role:'alert',className:'failure',hidden:true});
  const root=el('fieldset',{className:'agent stack assistant-monitor',ariaLabel:'Ход работы'},progress,...slots,error);
  area.append(root);
  let generation=0,timer,final;
  function action(op,title,data,cls=''){
    return button(title,async()=>{
      if(root.disabled)return;
      const args=data();
      if(!args)return;
      clearTimeout(timer);generation++;root.disabled=true;
      try{await api('jobs.'+op,args)}
      catch(e){if(root.isConnected)toast(agentError(e.message,explain))}
      await refresh();root.disabled=false;
    },cls);
  }
  const stop=action(ids.length>1?'stop_plan':'cancel','Остановить',()=>{
    if(confirm('Остановить работу? Уже отправленные запросы отозвать нельзя.'))return final;
  },'danger');
  stop.disabled=true;
  root.append(row(stop));
  async function refresh(){
    if(!root.isConnected)return;
    const current=++generation;
    const stale=()=>!root.isConnected||current!==generation;
    try{
      const list=await api('jobs.list');
      if(stale())return;
      const jobs=ids.map(id=>list.find(job=>job.id===id));
      // A linked job can leave the queue only after the chat turn has settled.
      if(jobs.includes(undefined)){
        root.replaceChildren(error);
        await onFinish();return;
      }
      progress.hidden=true;
      const last=jobs.at(-1);
      final={id:last.id,revision:last.revision};stop.disabled=false;
      for(const [index,job] of jobs.entries()){
        const slot=slots[index];
        const {id,status,revision}=job;
        if(slot.dataset.revision===String(revision))continue;
        const gate=status==='review'||status==='share'||status==='checkpoint';
        const name=job.research?'Исследование':job.specialist?.role||'Агент';
        const link=button('',()=>go('jobs',id),gate?'plan-job warn':'plan-job');
        link.append(el('span',{},name),el('span',{role:'status'},labels[status]));
        if(gate){
          const detail=await api('jobs.open',{id});
          if(stale())return;
          if(detail.revision!==revision)continue;
          const request=()=>({id,revision});
          const decision=status==='checkpoint'?resumePanel(ui,detail,action,request,true):
            agentPanels(ui,detail,action,request,null)[1];
          slot.replaceChildren(link,decision);
          slot.scrollIntoView({block:'nearest'});
        }else{
          slot.replaceChildren(link);
          if(job.error)slot.append(div('failure',agentError(job.error,explain)));
        }
        slot.dataset.revision=revision;
      }
      error.hidden=true;
      if(jobs.every(job=>['done','cancelled','failed','blocked'].includes(job.status))){
        stop.hidden=true;
        await onFinish();return;
      }
    }catch(e){
      if(stale())return;
      progress.hidden=true;error.textContent=agentError(e.message,explain);error.hidden=false;
    }
    if(!stale())timer=setTimeout(refresh,2000);
  }
  queueMicrotask(refresh);
}
