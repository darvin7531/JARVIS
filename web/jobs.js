import {agentError,agentPanels,jobTime,labels} from './agent.js';
import {researchReport} from './research.js';

export function monitorJobs(nav,{api,el},settings){
  const badges=[settings,nav.querySelector('[data-page=jobs]')].map(parent=>{
    const badge=el('span',{className:'jobs-badge',hidden:true,ariaLive:'polite'});
    parent.append(badge);return badge;
  });
  async function poll(){
    if(!nav.isConnected)return;
    try{
      const count=await api('jobs.badge');
      for(const badge of badges)if(badge.textContent!==String(count)){
        badge.hidden=!count;
        badge.ariaLabel=`Непрочитанных заданий: ${count}`;
        badge.textContent=String(count);
      }
    }catch{for(const badge of badges){badge.hidden=true;badge.textContent=''}}
    if(nav.isConnected)setTimeout(poll,4000);
  }
  queueMicrotask(poll);
}

export function jobPermissions({el,muted},{selected,grants,brief}){
  const lines=[];
  if(brief?.auto_reads)lines.push(muted(brief.coordinator.destination.kind!=='local'?`До ${brief.auto_reads} чтений. Передача только с подтверждением.`:`Автоматически: до ${brief.auto_reads} выз. на весь план. Дальше JARVIS спросит разрешение.`));
  for(const [index,item] of selected.entries()){
    const name=item.builtin==='tasks'?'Список задач':item.builtin?`Память · ${item.host}`:`Проект · ${item.tool}`;
    const args=grants.filter(g=>g.index===index).map(g=>g.arguments);
    if(brief?.auto_reads){lines.push(muted(name));continue}
    lines.push(muted(name+(args.length?' · без подтверждения только для:':' · с подтверждением')));
    if(args.length)lines.push(el('pre',{className:'review',tabIndex:0},JSON.stringify(args,null,2)));
  }
  return lines;
}

const stages={work:'Подготовка ответа',check:'Проверка',revise:'Доработка',recheck:'Повторная проверка',
  replan:'Поиск другого подхода',join:'Итоговый ответ'};
function reason(code,explain){
  if(code==='planned')return 'Запланированная пауза';
  if(code==='revision_failed')return 'Координатор отклонил доработанный ответ';
  if(code==='agent_interrupted')return 'Запрос к модели прерван';
  if(code==='invalid_plan')return 'Ответ модели не соответствует формату плана';
  return agentError(code,explain);
}
export function resumePanel({el,muted,field,row,toast,explain},job,action,request,inline=false){
  const pause=job.checkpoint.history.at(-1);
  const note=el('textarea',{id:'job-note',rows:3,autocomplete:'off',required:pause.reason==='revision_failed'});
  const when=el('input',{id:'job-resume-at',type:'datetime-local',autocomplete:'off'});
  const consent=el('input',{id:'job-resume-consent',type:'checkbox',autocomplete:'off'});
  const resume=action('resume','Продолжить шаг',()=>{
    if(!consent.checked||!note.reportValidity()||!when.reportValidity())return;
    if((note.required||note.value)&&!note.value.trim()){note.focus();return toast('Уточните, что изменить в ответе.')}
    const size=new TextEncoder().encode(note.value).length;
    if(size>2048){note.focus();return toast(`Сократите указание: ${size} из 2048 байт UTF-8.`)}
    const at=when.value?new Date(when.value).getTime()/1000:0,now=Date.now()/1000;
    if(when.value&&!(at>now&&at<=now+90*86400)){
      when.focus();return toast('Выберите будущее время в пределах 90 дней или оставьте поле пустым.');
    }
    consent.checked=false;resume.disabled=true;
    return {...request(),class:'public',background:true,note:note.value,at};
  },'primary');
  resume.disabled=true;
  consent.onchange=()=>resume.disabled=!consent.checked;
  note.oninput=when.oninput=()=>{consent.checked=false;resume.disabled=true};
  const target=({model,base_url})=>`${model} на ${base_url}`;
  const coordinator=`координатор (${target(job.brief.coordinator.destination)})`;
  const recipients=job.stage==='join'?`Указание получит только ${coordinator}.`:
    `Указание получат специалист «${job.specialist.role}» (${target(job.destination)}) и ${coordinator}.`;
  return el('div',{className:'panel stack',id:'plan-decision',tabIndex:-1},
    el('h2',{className:'warn'},inline&&note.required?'Нужно ваше уточнение':reason(pause.reason,explain)),
    inline&&job.feedback?el('p',{},job.feedback):muted(`${stages[pause.stage]} · ${jobTime(pause.at)}`),
    inline?null:muted('Шаг занимает место в очереди. Готовые шаги и выполненные вызовы не повторятся. Разрешения на инструменты не изменятся.'),
    field(inline?'Что учесть при продолжении?':`Публичное указание · ${note.required?'обязательно':'необязательно'}, до 2048 байт UTF-8`,note),
    inline?el('details',{},el('summary',{},'Получатели и время запуска'),muted(recipients),
      field('Когда продолжить · без даты — сразу',when)):
      el('div',{},field('Когда продолжить · местное время, до 90 дней. Без даты — сразу.',when),muted(recipients)),
    el('label',{className:'check'},consent,
      pause.reason==='usage_pending'?'Подтверждаю, что расход сверен и данные публичны. ':'Подтверждаю, что данные публичны. ',
      'Разрешаю передать указание и продолжить работу в фоне.'),
    row(resume));
}

export async function renderJobs(view,ui,id){
  const {api,el,row,div,stack,panel,button,select,field,muted,toast,go,explain}=ui;
  const list=div('jobs-list stack'),detail=el('fieldset',{className:'agent stack',ariaLabel:'Задание'});
  const error=el('div',{className:'failure',role:'alert',hidden:true});
  const create=button('Новое задание',()=>go('agent'));
  const profile=select('jobs-profile',{'':'Все исполнители'});
  const waiting=['review','share','checkpoint'];
  const activeStates=['queued','running',...waiting];
  const status=select('jobs-status',{'':'Все статусы',...Object.fromEntries(
    [...activeStates,'done','failed','blocked','cancelled'].map(key=>[key,labels[key]]))});
  let archive=null;
  const toggle=button('Архив',()=>page(archive===null?0:null));
  const paging=row();
  paging.hidden=true;
  const sidebar=el('fieldset',{className:'agent stack',ariaLabel:'Очередь'},row(create,toggle),paging,
    div('jobs-filters',field('Исполнитель',profile),field('Статус',status)),list);
  view.append(error,div('jobs',sidebar,detail));
  profile.onchange=status.onchange=()=>selectJob(id);
  let timer,generation=0,previous,shown,ack;

  function page(number,next){
    archive=number;
    profile.value=status.value='';
    toggle.textContent=archive===null?'Архив':'К очереди';
    paging.hidden=archive===null;
    return selectJob(next);
  }
  async function selectJob(next){
    clearTimeout(timer);id=next;previous=undefined;
    sidebar.disabled=detail.disabled=true;
    await refresh();
    sidebar.disabled=detail.disabled=false;
  }
  function assigned({specialist:s,research}){
    if(research)return 'Исследование';
    if(!s)return 'Агент';
    if(s.plan)return `${s.role} · план: ${s.position} из ${s.total}`;
    return s.total>1?`${s.role} · цепочка: ${s.position} из ${s.total}`:s.role;
  }
  function action(op,title,data,cls=''){
    const control=button(title,async()=>{
      const args=data();
      if(!args||detail.disabled)return;
      if(op==='delete'&&!confirm('Удалить задание, результаты и ответ с сервера? Восстановить их не получится.'))return;
      if(op==='stop_plan'&&!confirm('Остановить все незавершённые задания плана? Уже отправленные запросы отозвать нельзя.'))return;
      clearTimeout(timer);generation++;sidebar.disabled=detail.disabled=true;
      try{
        await api('jobs.'+op,args);
        if(op==='delete')id=undefined;
        if(op==='resume')status.value='';
      }catch(e){if(view.isConnected)toast(agentError(e.message,explain))}
      if(view.isConnected)await refresh();
      sidebar.disabled=detail.disabled=false;
    },cls);
    control.id='job-'+op;
    return control;
  }
  const progress=div('stack');
  const active=job=>activeStates.includes(job.status);
  function showPlan(job,items){
    const group=items.filter(j=>j.specialist?.plan&&j.specialist.chain===job.specialist.chain)
      .sort((a,b)=>a.specialist.position-b.specialist.position);
    const completed=group.filter(j=>j.status==='done').length;
    const stop=group.some(active)?action('stop_plan','Остановить план',()=>({id:job.id,revision:job.revision}),'danger'):null;
    progress.replaceChildren(div('row spread',el('strong',{ariaLive:'polite'},`План · готово ${completed} из ${job.specialist.total}`),stop));
    for(const item of group){
      const s=item.specialist;
      const pending=waiting.includes(item.status);
      const link=button('',async()=>{
        if(item.id!==id){
          profile.value=status.value='';
          await selectJob(item.id);
        }
        if(pending&&shown?.id===item.id)detail.querySelector('#plan-decision')?.focus();
      },pending?'plan-job warn':'plan-job');
      if(item.id===job.id)link.ariaCurrent='true';
      const after=item.after.map(dep=>group.find(j=>j.id===dep)?.specialist.position).join(', ');
      link.append(el('span',{},`${s.position}. ${s.role}${after?' · после '+after:''}`),el('span',{},labels[item.status]));
      progress.append(link);
    }
  }
  function archivedOutput(job,index,archived){
    const labels={result:'Исходный результат',shared:'Передано модели',both:'Результат целиком передан модели'};
    const body=stack();
    function render(full){
      body.replaceChildren();
      for(const [key,{text,size}] of Object.entries(archived)){
        body.append(muted(`${labels[key]} · ${size.toLocaleString('ru-RU')} зн.`),
          el('pre',{className:'review',tabIndex:0},full?full[key]:text+'…'));
      }
      toggle.textContent=full?'Свернуть результат':'Показать полный результат';
      toggle.ariaExpanded=String(!!full);
    }
    const toggle=button('',async()=>{
      if(toggle.ariaExpanded==='true')return render();
      toggle.disabled=true;
      try{
        const full=await api('jobs.result',{id:job.id,revision:job.revision,index});
        if(toggle.isConnected&&shown===job&&id===job.id)render(full);
      }catch(e){if(toggle.isConnected)toast(explain(e))}
      finally{toggle.disabled=false}
    });
    render();
    return stack(row(toggle),body);
  }
  function show(job,items){
    const request=()=>({id:job.id,revision:job.revision});
    ack=action('ack','Отметить прочитанным',request);
    ack.hidden=!job.unread;
    const plan=job.specialist?.plan;
    const controls=row(ack,active(job)?(plan?null:action('cancel','Остановить',request,'danger')):action('delete','Удалить',request,'danger'));
    const [header,...rest]=agentPanels(ui,job.research?{...job,answer:''}:job,action,request,controls);
    if(job.research)rest.push(researchReport(ui,job));
    const settings=stack(muted(`Время запуска: ${jobTime(job.at)} · Обновлено: ${jobTime(job.updated)}`));
    if(job.specialist){
      header.prepend(el('strong',{className:'accent'},assigned(job)));
      if(plan){
        if(['running','queued'].includes(job.status)&&job.stage!=='join')header.append(el('strong',{},stages[job.stage]));
        if(job.brief.task)header.append(div('agent-text',job.brief.task));
        if(job.feedback)header.append(div('agent-text',el('strong',{},'Замечания координатора: '),job.feedback));
        if(job.approach)header.append(div('agent-text',el('strong',{},'Новый подход координатора: '),job.approach));
        if(job.guidance)header.append(div('agent-text',el('strong',{},'Ваше указание: '),job.guidance));
        header.append(progress);
        if(job.specialist.checkpoints){
          const {before,replan,history}=job.checkpoint;
          const paused=job.status==='checkpoint';
          if(paused)rest.unshift(resumePanel(ui,job,action,request));
          const past=paused?history.slice(0,-1):history;
          if(past.length)settings.append(el('details',{},el('summary',{},`История пауз · ${past.length}`),
            ...past.map(item=>stack(el('strong',{},reason(item.reason,explain)),
              muted(`${stages[item.stage]} · ${jobTime(item.at)}`),
              item.note?div('agent-text',item.note):null,
              item.resumeAt!=null?muted('Продолжение: '+jobTime(item.resumeAt)):null))));
          if(before&&!history.length&&job.status==='queued')settings.append(muted('Перед началом шага запланирована пауза.'));
          if(replan&&job.stage!=='join')settings.append(muted('После двух отказов координатор может один раз предложить другой подход.'));
        }
      }
      const brief=el('details',{},el('summary',{},'Инструкции и входные данные'),div('agent-text',job.brief.instructions));
      if(job.brief.source)brief.append(muted('Переданный фрагмент'),div('agent-text',job.brief.source.text));
      settings.append(brief);
    }
    if(job.status==='done'){
      const handoff=button('Передать специалисту',()=>go('specialists',{...request(),text:job.answer}));
      handoff.id='job-handoff';
      controls.prepend(handoff);
    }
    if(!active(job))controls.prepend(button('Разобрать опыт',()=>go('experience',request())));
    if(!plan)for(const dependency of job.after){
      const parent=items.find(item=>item.id===dependency);
      if(parent)settings.append(muted(`После: ${assigned(parent)} · ${parent.goal} · ${jobTime(parent.at)}`));
      else settings.append(button(`Открыть зависимость ${job.after.indexOf(dependency)+1}`,()=>go('jobs',dependency)));
    }
    if(job.selected.length)settings.append(el('details',{},el('summary',{},'Инструменты и разрешения'),...jobPermissions(ui,job)));
    header.append(settings);
    detail.replaceChildren(header,...rest);
    detail.querySelectorAll('.agent-event').forEach((card,index)=>{
      const {archived}=job.events[index];
      if(archived)card.append(archivedOutput(job,index,archived));
    });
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
      const result=archive===null?null:await api('jobs.archive',{page:archive});
      const items=result?result.items:await api('jobs.list');
      if(!view.isConnected||current!==generation)return;
      if(result){
        archive=result.page;
        const newer=button('Новее',()=>page(result.newer));
        const older=button('Старее',()=>page(result.older));
        newer.disabled=!result.newer;older.disabled=!result.older;
        paging.replaceChildren(newer,muted('Архив · '+result.page),older);
        paging.hidden=!result.page;
      }else if(id&&!items.some(job=>job.id===id)){
        try{
          const job=await api('jobs.open',{id});
          if(!view.isConnected||current!==generation)return;
          if(job.archive)return page(job.archive,id);
        }catch(e){if(e.message!=='stale_review')throw e}
        if(!view.isConnected||current!==generation)return;
      }
      const snapshot=JSON.stringify(items);
      if(snapshot!==previous){
        const profiles=new Map([['','Все исполнители'],['agent','Агент']]);
        if(items.some(job=>job.research))profiles.set('research','Исследование');
        for(const {specialist:s} of items)if(s&&!profiles.has(s.id))profiles.set(s.id,s.role);
        const filter=profile.value;
        profile.replaceChildren(...Array.from(profiles,([value,name])=>el('option',{value},name)));
        if(profiles.has(filter))profile.value=filter;
        const visible=items.filter(job=>(!profile.value||(job.research?'research':job.specialist?.id??'agent')===profile.value)
          &&(!status.value||job.status===status.value));
        const selected=visible.find(job=>job.id===id)||visible.find(job=>job.unread)||visible[0];
        id=selected?.id;
        if(!selected){
          const empty=result?'Здесь нет архивных заданий.':'В очереди пока нет заданий. В разделе «Агент» выберите запуск в фоне.';
          detail.replaceChildren(panel(muted(items.length?'Нет заданий с такими фильтрами.':empty)));
          shown=null;
        }else if(shown?.id!==id||selected.revision!==shown.revision||selected.status==='running'){
          const job=await api('jobs.open',{id});
          if(!view.isConnected||current!==generation)return;
          show(job,items);
        }else ack.hidden=!selected.unread;
        if(shown?.specialist?.plan)showPlan(shown,items);
        const remove=detail.querySelector('#job-delete');
        if(remove){
          remove.disabled=shown.referenced||items.some(item=>item.after.includes(id));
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
      if(archive===null&&view.isConnected&&current===generation)timer=setTimeout(refresh,2000);
    }
  }
  await refresh();
}
