import {agentError,agentPanels,jobTime,labels} from './agent.js';

export function monitorJobs(nav,{api,el}){
  const badge=el('span',{className:'jobs-badge',hidden:true,ariaLive:'polite'});
  nav.querySelector('[data-page=jobs]').append(badge);
  async function poll(){
    if(!nav.isConnected)return;
    try{
      const count=await api('jobs.badge');
      if(badge.textContent!==String(count)){
        badge.hidden=!count;
        badge.ariaLabel=`Непрочитанных заданий: ${count}`;
        badge.textContent=String(count);
      }
    }catch{badge.hidden=true;badge.textContent=''}
    if(nav.isConnected)setTimeout(poll,4000);
  }
  queueMicrotask(poll);
}

export async function renderJobs(view,ui,id){
  const {api,el,row,div,stack,panel,button,select,field,muted,toast,go,explain}=ui;
  const list=div('jobs-list stack'),detail=el('fieldset',{className:'agent stack',ariaLabel:'Задание'});
  const error=el('div',{className:'failure',role:'alert',hidden:true});
  const create=button('Новое задание',()=>go('agent'));
  const profile=select('jobs-profile',{'':'Все исполнители'});
  const status=select('jobs-status',{'':'Все статусы',...Object.fromEntries(
    ['queued','running','review','share','done','failed','blocked','cancelled'].map(key=>[key,labels[key]]))});
  const sidebar=el('fieldset',{className:'agent stack',ariaLabel:'Очередь'},create,
    div('jobs-filters',field('Исполнитель',profile),field('Статус',status)),list);
  view.append(error,div('jobs',sidebar,detail));
  profile.onchange=status.onchange=()=>selectJob(id);
  let timer,generation=0,previous,shown,ack;

  async function selectJob(next){
    clearTimeout(timer);id=next;previous=undefined;
    sidebar.disabled=detail.disabled=true;
    await refresh();
    sidebar.disabled=detail.disabled=false;
  }
  function assigned({specialist:s}){
    if(!s)return 'Агент';
    return s.total>1?`${s.role} · цепочка: ${s.position} из ${s.total}`:s.role;
  }
  function action(op,title,data,cls=''){
    const control=button(title,async()=>{
      const args=data();
      if(!args||detail.disabled)return;
      if(op==='delete'&&!confirm('Удалить задание, результаты и ответ с сервера? Восстановить их не получится.'))return;
      clearTimeout(timer);generation++;sidebar.disabled=detail.disabled=true;
      try{
        await api('jobs.'+op,args);
        if(op==='delete')id=undefined;
      }catch(e){if(view.isConnected)toast(agentError(e.message,explain))}
      if(view.isConnected)await refresh();
      sidebar.disabled=detail.disabled=false;
    },cls);
    control.id='job-'+op;
    return control;
  }
  function show(job,items){
    const request=()=>({id:job.id,revision:job.revision});
    ack=action('ack','Отметить прочитанным',request);
    ack.hidden=!job.unread;
    const active=['queued','running','review','share'].includes(job.status);
    const controls=row(ack,active?action('cancel','Остановить',request,'danger'):action('delete','Удалить',request,'danger'));
    const [header,...rest]=agentPanels(ui,job,action,request,controls);
    const settings=stack(muted(`Время запуска: ${jobTime(job.at)} · Обновлено: ${jobTime(job.updated)}`));
    if(job.specialist){
      header.prepend(el('strong',{className:'accent'},assigned(job)));
      const brief=el('details',{},el('summary',{},'Инструкции и входные данные'),div('agent-text',job.brief.instructions));
      if(job.brief.source)brief.append(muted('Переданный фрагмент'),div('agent-text',job.brief.source.text));
      settings.append(brief);
    }
    if(job.status==='done'){
      const handoff=button('Передать специалисту',()=>go('specialists',{...request(),text:job.answer}));
      handoff.id='job-handoff';
      controls.prepend(handoff);
    }
    for(const dependency of job.after){
      const parent=items.find(item=>item.id===dependency);
      if(parent)settings.append(muted(`После: ${assigned(parent)} · ${parent.goal} · ${jobTime(parent.at)}`));
    }
    const permissions=el('details',{},el('summary',{},'Инструменты и разрешения'));
    for(const [index,item] of job.selected.entries()){
      const name=item.builtin?`Память · ${item.host}`:`Проект · ${item.tool}`;
      const grants=job.grants.filter(g=>g.index===index).map(g=>g.arguments);
      permissions.append(muted(name+(grants.length?' · без подтверждения только для:':' · с подтверждением')));
      if(grants.length)permissions.append(el('pre',{className:'review'},JSON.stringify(grants,null,2)));
    }
    if(job.selected.length)settings.append(permissions);
    header.append(settings);
    detail.replaceChildren(header,...rest);
    shown=job;
  }
  function entry(job){
    const item=button('',()=>{if(job.id!==id)selectJob(job.id)},'job-item');
    if(job.id===id)item.ariaCurrent='true';
    const state=el('span',{className:job.unread?'accent':'muted'},labels[job.status]);
    if(job.unread)state.prepend(el('span',{className:'dot',ariaLabel:'Не прочитано'}));
    item.append(state,el('span',{},assigned(job)),el('strong',{},job.goal),el('small',{},jobTime(job.at)));
    return item;
  }
  async function refresh(){
    if(!view.isConnected)return;
    const current=++generation;
    try{
      const items=await api('jobs.list');
      if(!view.isConnected||current!==generation)return;
      const snapshot=JSON.stringify(items);
      if(snapshot!==previous){
        const profiles=new Map([['','Все исполнители'],['agent','Агент']]);
        for(const {specialist:s} of items)if(s&&!profiles.has(s.id))profiles.set(s.id,s.role);
        const filter=profile.value;
        profile.replaceChildren(...Array.from(profiles,([value,name])=>el('option',{value},name)));
        if(profiles.has(filter))profile.value=filter;
        const visible=items.filter(job=>(!profile.value||(job.specialist?.id??'agent')===profile.value)
          &&(!status.value||job.status===status.value));
        const selected=visible.find(job=>job.id===id)||visible.find(job=>job.unread)||visible[0];
        id=selected?.id;
        if(!selected){
          detail.replaceChildren(panel(muted(items.length?'Нет заданий с такими фильтрами.':'В очереди пока нет заданий. В разделе «Агент» выберите запуск в фоне.')));
          shown=null;
        }else if(shown?.id!==id||selected.revision!==shown.revision||selected.status==='running'){
          const job=await api('jobs.open',{id});
          if(!view.isConnected||current!==generation)return;
          show(job,items);
        }else ack.hidden=!selected.unread;
        const remove=detail.querySelector('#job-delete');
        if(remove){
          remove.disabled=items.some(item=>item.after.includes(id));
          remove.textContent=remove.disabled?'Есть зависимые задания':'Удалить';
        }
        list.replaceChildren(...visible.map(entry));
        if(!previous)list.querySelector('[aria-current]')?.scrollIntoView({block:'nearest',inline:'nearest'});
        previous=snapshot;
      }
      error.hidden=true;
    }catch(e){
      if(current!==generation)return;
      error.textContent=explain(e);error.hidden=false;
    }finally{
      if(view.isConnected&&current===generation)timer=setTimeout(refresh,2000);
    }
  }
  await refresh();
}
