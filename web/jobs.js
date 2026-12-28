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
  const {api,el,row,div,stack,panel,button,muted,toast,go,explain}=ui;
  const list=div('jobs-list stack'),detail=el('fieldset',{className:'agent stack',ariaLabel:'Задание'});
  const error=el('div',{className:'failure',role:'alert',hidden:true});
  const create=button('Новое задание',()=>go('agent'));
  view.append(error,div('jobs',stack(create,list),detail));
  let timer,generation=0,previous,shown,ack;

  function action(op,title,data,cls=''){
    const control=button(title,async()=>{
      const args=data();
      if(!args||detail.disabled)return;
      if(op==='delete'&&!confirm('Удалить задание, результаты и ответ с сервера? Восстановить их не получится.'))return;
      clearTimeout(timer);generation++;detail.disabled=true;
      try{
        await api('jobs.'+op,args);
        if(op==='delete')id=undefined;
      }catch(e){if(view.isConnected)toast(agentError(e.message,explain))}
      if(view.isConnected)await refresh();
      detail.disabled=false;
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
    for(const dependency of job.after){
      const parent=items.find(item=>item.id===dependency);
      if(parent)settings.append(muted(`После: ${parent.goal} · ${jobTime(parent.at)}`));
    }
    const permissions=el('details',{},el('summary',{},'Инструменты и разрешения'));
    for(const [index,item] of job.selected.entries()){
      const name=item.builtin?`Память · ${item.host}`:`Проект · ${item.tool}`;
      const grants=job.grants.filter(g=>g.index===index).map(g=>g.arguments);
      permissions.append(muted(name+(grants.length?' · без подтверждения только для:':' · с подтверждением')));
      if(grants.length)permissions.append(el('pre',{className:'review'},JSON.stringify(grants,null,2)));
    }
    settings.append(permissions);
    header.append(settings);
    detail.replaceChildren(header,...rest);
    shown=job;
  }
  function entry(job){
    const item=button('',()=>{if(job.id!==id)go('jobs',job.id)},'job-item');
    if(job.id===id)item.ariaCurrent='true';
    const state=el('span',{className:job.unread?'accent':'muted'},labels[job.status]);
    if(job.unread)state.prepend(el('span',{className:'dot',ariaLabel:'Не прочитано'}));
    item.append(state,el('strong',{},job.goal),el('small',{},jobTime(job.at)));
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
        const selected=items.find(job=>job.id===id)||items.find(job=>job.unread)||items[0];
        id=selected?.id;
        if(!selected){
          detail.replaceChildren(panel(muted('В очереди пока нет заданий. В разделе «Агент» выберите запуск в фоне.')));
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
        list.replaceChildren(...items.map(entry));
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
