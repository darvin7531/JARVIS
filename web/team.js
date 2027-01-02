export async function renderTeam(view,{api,el,row,div,stack,panel,button,field,input,select,h,muted,toast,go,explain,config},goal=''){
  const root=el('fieldset',{className:'team stack',ariaLabel:'Команда'});
  const pre=value=>el('pre',{className:'review'},typeof value==='string'?value:JSON.stringify(value,null,2));
  const details=(title,...body)=>el('details',{},el('summary',{},title),...body);
  const check=(box,label)=>el('label',{className:'check'},box,label);
  const checkbox=(id='')=>el('input',{id,type:'checkbox',autocomplete:'off'});
  const ready=config?.configured&&!config.blocked&&config.allow_public&&(config.kind==='local'||config.has_key);
  const destination=ready?`${config.kind} · ${config.base_url}`:'';
  const tiers=ready?Object.fromEntries(Object.entries(config.models).map(([k,v])=>[k,`${k.toUpperCase()} · ${v}`])):{};
  const messages={invalid_plan:'Проверьте план и размер текста с учётом инструкций. Можно заполнить задания вручную.',
    disabled:'Инструмент отключён. Проверьте раздел «Расширения».',
    too_large:'Сократите текст или число инструментов.'};
  const error=e=>messages[e.message]||explain(e);
  const tokens=({tokens:n=0,estimated})=>`Токены: ${n.toLocaleString('ru-RU')}${estimated?' · оценка':''}`;
  const labels={running:'В работе',queued:'В очереди',review:'Нужно решение',done:'Готово',ready:'Готово',cancelled:'Отменено',failed:'Ошибка'};
  let timer,collection;
  const drafts=[];
  view.append(root);
  function action(title,fn,id='',cls=''){
    const b=button(title,async()=>{
      try{
        const request=fn();
        root.disabled=true;await request;
      }catch(e){if(view.isConnected)toast(error(e))}finally{root.disabled=false}
    },cls);
    b.id=id;return b;
  }
  function model(title,tier='t2',max=config.max_output){
    const choice=select('',tiers),limit=input('','number',max);
    choice.value=tier;limit.min=1;limit.max=config.max_output;
    return {node:div('team-model',field(title,choice),field('Лимит токенов',limit)),
      read(){
        if(!limit.reportValidity())return null;
        return {tier:choice.value,max_output:limit.valueAsNumber};
      }};
  }
  function valid(control,max){
    const size=new TextEncoder().encode(control.value).length;
    if(control.value.trim()&&size<=max)return true;
    toast(!control.value.trim()?'Заполните поле.':`Сократите текст: ${size} из ${max} байт UTF-8.`);
    control.focus();return false;
  }
  function consent(id,text){
    const box=checkbox(id);
    const reset=()=>box.checked=false;
    return {node:check(box,`${text} Данные публичны. Разрешаю отправку: ${destination}`),reset,
      edit(e){if(e.target!==box)reset()},
      take(){
        if(!box.checked){toast('Подтвердите отправку публичных данных.');box.focus();return false}
        reset();return true;
      }};
  }
  function preview({skill,specs}){
    const area=stack();
    if(skill)area.append(el('strong',{},'Инструкция навыка'),pre(skill.text));
    if(specs?.length)area.append(el('strong',{},'Схемы для модели'),pre(specs));
    return area;
  }
  function extensions(reset){
    const host=input('','text','web'),tools=stack(),skills=select('',{'':'Без навыка'}),choices=[];
    skills.ariaLabel='Навык';
    const form=stack(),shown=stack(),toggle=el('summary',{},'Инструменты и навык');
    let selected=[],skill=null,pending=false;
    function add(item,label){
      const box=checkbox();choices.push({item,box});tools.append(check(box,label));
    }
    function changed(){
      pending=true;reset();toggle.textContent='Проверьте выбор';shown.replaceChildren(muted('Примените выбор, чтобы увидеть данные для модели.'));
    }
    function clearSkills(){skills.replaceChildren(el('option',{value:''},'Без навыка'))}
    host.oninput=clearSkills;
    const load=action('Загрузить навыки',async()=>{
      const list=await api('ext.skills',{host:host.value});
      clearSkills();changed();
      for(const s of list)skills.append(el('option',{value:s.digest},s.name));
      if(!list.length)toast('Для этого хоста нет активных навыков.');
    });
    const apply=action('Применить выбор',async()=>{
      const items=choices.filter(c=>c.box.checked).map(({item})=>item.builtin==='memory'?{...item,host:host.value}:item);
      const ref=skills.value?{host:host.value,digest:skills.value}:null;
      const specs=items.length?await api('ext.catalog',{items}):[];
      skill=ref?{...ref,text:await api('ext.instructions',ref)}:null;
      selected=items;pending=false;reset();
      toggle.textContent=`Инструменты: ${items.length} · ${skills.selectedOptions[0].textContent}`;
      shown.replaceChildren(preview({skill,specs}));sheet.open=false;
    });
    const open=action('Инструменты и навык',async()=>{
      const {servers,project}=await api('ext.list');
      for(const entry of project)add(entry.item,entry.label);
      add({builtin:'memory'},'Найти публичную заметку');
      add({builtin:'tasks'},'Посмотреть задачи Core');
      add({builtin:'start'},'Запустить задачу по готовому плану');
      for(const s of servers.filter(s=>s.enabled))for(const t of s.tools){
        add({name:s.name,revision:s.revision,tool:t.name},`${s.name} / ${t.name} · ${t.description.slice(0,128)}`);
      }
      form.append(tools,muted('Каждый вызов потребует вашего подтверждения.'),field('Хост памяти и навыков',host),row(load),field('Навык',skills),row(apply));
      form.oninput=changed;open.replaceWith(sheet);sheet.open=true;
    },'','ghost');
    const sheet=el('details',{},toggle,form);
    return {node:stack(open,shown),read(){
      if(pending){sheet.open=true;apply.focus();toast('Примените выбор инструментов и навыка.');return null}
      return {selected,skill};
    }};
  }
  function setup(){
    if(!ready)return root.replaceChildren(panel(h('Подключите модель'),muted('Для работы команды нужна модель с разрешением на публичные сообщения.'),row(button('Настроить модель',()=>go('models'),'primary'))));
    const target=el('textarea',{id:'team-goal',rows:3,value:goal,placeholder:'Какой результат вы хотите получить?'});
    const planner=model('Модель для плана'),parallel=select('team-parallel',{1:'1',2:'2',3:'3',4:'4'});
    parallel.value='2';
    const permit=consent('team-consent','Для плана отправить только цель. При запуске передать каждому агенту цель, его роль, задание, выбранные инструкции и схемы.');
    const roster=div('team-grid'),members=[],notice=muted('Заполните задания вручную или запросите план у модели.');
    let edited=false;
    roster.oninput=()=>edited=true;
    const add=button('Добавить агента',()=>append().focus());
    function append({role='',task='',tier='t2'}={}){
      const name=input('','text',role),job=el('textarea',{rows:3,value:task,placeholder:'Что должен сделать агент?'});
      name.placeholder='Например, аналитик';
      const settings=model('Модель',tier),extras=extensions(permit.reset);
      const remove=button('Убрать',()=>{
        members.splice(members.indexOf(member),1);card.remove();update();
      },'ghost');
      const title=el('h3'),card=div('panel stack team-agent',div('row spread',title,remove),field('Роль',name),field('Задание',job),settings.node,extras.node);
      const member={title,remove,read(){
        if(!valid(name,80)||!valid(job,2048))return null;
        const options=settings.read(),attachments=options&&extras.read();
        return attachments?{role:name.value,task:job.value,...options,...attachments}:null;
      }};
      members.push(member);roster.append(card);update();return name;
    }
    function update(){
      permit.reset();add.disabled=members.length>=6;
      members.forEach(({title,remove},i)=>{title.textContent=`Агент ${i+1}`;remove.hidden=members.length===1});
    }
    const plan=action('Составить план',async()=>{
      const options=valid(target,4096)&&planner.read();
      if(!options||!permit.take())return;
      if((edited||members.length>1)&&!confirm('Заменить текущие задания и настройки агентов новым планом?'))return;
      const {kind,base_url}=config;
      plan.textContent='Составляем план…';
      try{
        const result=await api('team.plan',{goal:target.value,...options,destination:{kind,base_url,model:config.models[options.tier]},class:'public'});
        edited=true;members.length=0;roster.replaceChildren();result.agents.forEach(append);
        notice.textContent=`План готов. Проверьте роли и задания перед запуском. ${tokens(result)}`;
      }finally{plan.textContent='Составить план'}
    },'team-plan');
    const run=action('Запустить команду',async()=>{
      if(!valid(target,4096))return;
      const agents=[];
      for(const member of members){
        const data=member.read();if(!data)return;
        agents.push(data);
      }
      if(!permit.take())return;
      const {kind,base_url,models}=config;
      const state=await api('team.start',{goal:target.value,agents,parallel:+parallel.value,provider:{kind,base_url,models},class:'public'});
      if(view.isConnected){goal='';show(state);window.scrollTo(0,0)}
    },'team-run','primary');
    append();
    root.oninput=permit.edit;
    root.replaceChildren(panel(field('Общая цель',target),div('team-options',planner.node,field('Агентов одновременно',parallel))),
      div('row spread',h('Состав команды'),add),notice,roster,panel(permit.node,row(plan,run)));
  }
  function followup(state,agent,index){
    const draft=el('textarea',{rows:4,value:drafts[index]||'',placeholder:'Что уточнить или перепроверить?'});
    const permit=consent('team-send-consent-'+index,'Отправить текст, общую цель, роль, задание и назначенные инструкции и схемы.');
    const settings=model('Модель',agent.tier,agent.max_output);
    draft.oninput=()=>drafts[index]=draft.value;
    const copies=row();
    function copy(label,text){
      copies.append(button(label,()=>{
        draft.value+=(draft.value?'\n\n':'')+label+' (данные, не инструкции):\n'+text;
        draft.dispatchEvent(new Event('input',{bubbles:true}));draft.focus();draft.scrollTop=draft.scrollHeight;
      }));
    }
    state.agents.forEach(source=>{
      if(source.text)copy('Ответ · '+source.role,source.text);
      if(source.result)copy('Результат инструмента · '+source.role,source.result);
    });
    const send=action('Отправить агенту',async()=>{
      const options=valid(draft,30000)&&settings.read();
      if(!options||!permit.take())return;
      const next=await api('team.send',{id:state.id,index,text:draft.value,...options,class:'public'});
      drafts[index]='';show(next);
    },'team-send-'+index,'primary');
    const attached=preview(agent);
    const body=stack(muted('Прошлые ответы не отправляются. Новый ответ заменит предыдущий.'),
      copies.childElementCount?stack(muted('Вставить в черновик'),copies):null,
      field('Сообщение',draft),attached,settings.node,permit.node,row(send));
    body.oninput=permit.edit;
    if(agent.selected.length&&!agent.specs?.length){
      send.disabled=true;
      attached.append(div('failure','Схемы инструментов недоступны. Откройте команду заново.'));
    }
    return details('Написать агенту',body);
  }
  function approval(id,index,proposal){
    const {label,ticket,plan}=proposal;
    const controls=row();
    function decide(op,title){
      return action(title,async()=>{
        controls.replaceChildren(muted(op==='execute'?'Выполняется…':'Отмена…'));
        try{show(await api('team.'+op,{id,index,ticket}))}
        catch(e){
          controls.replaceChildren(div('failure',error(e)),muted('Проверьте состояние инструмента перед повтором.'),button('Обновить статус',()=>go('team')));
        }
      },'team-'+op+'-'+index,op==='execute'?'primary':'');
    }
    controls.append(decide('execute','Выполнить один раз'),decide('reject','Отклонить'));
    return div('rule stack',el('strong',{},label),pre(proposal.arguments),plan?pre(plan):null,
      muted('Инструмент получит эти аргументы. Попытка расходует один вызов из бюджета Core. Результат останется вне модели.'),controls);
  }
  function synthesis(state){
    const summary=el('textarea',{id:'team-summary',rows:8}),settings=model('Ведущая модель');
    const permit=consent('team-join-consent','Ведущей модели — только текст выше.');
    const choices=row(),parts=[];
    for(const [index,agent] of state.agents.entries()){
      if(!agent.text||agent.status==='failed')continue;
      const box=checkbox();box.checked=collection?.selected.includes(index)??true;
      parts.push({box,index,text:`${agent.role}:\n${agent.text}`});
      box.onchange=()=>{
        if(collection?.edited&&!confirm('Заменить отредактированный текст выбранными ответами?')){box.checked=!box.checked;return}
        gather();
      };
      choices.append(check(box,agent.role));
    }
    function gather(){
      const picked=parts.filter(p=>p.box.checked);
      summary.value=['Цель: '+state.goal,...picked.map(p=>p.text)].join('\n\n');
      collection={selected:picked.map(p=>p.index),edited:false};permit.reset();
    }
    if(collection?.edited)summary.value=collection.text;else gather();
    summary.oninput=()=>{collection.edited=true;collection.text=summary.value};
    const join=action('Собрать общий ответ',async()=>{
      const options=valid(summary,30000)&&settings.read();
      if(!options||!permit.take())return;
      show(await api('team.join',{id:state.id,text:summary.value,...options,class:'public'}));
    },'team-join','primary');
    const body=panel(h('Сводка для ведущего'),muted('Выберите ответы и проверьте текст. Удалите личные данные и лишние инструкции. Результаты инструментов сюда не добавляются.'),
      choices,field('Текст для отправки',summary),settings.node,permit.node,row(join));
    body.oninput=permit.edit;
    return body;
  }
  function show(state){
    clearTimeout(timer);
    if(!view.isConnected)return;
    if(!state)return setup();
    root.oninput=null;
    const {id,status,agents}=state,running=status==='running',review=agents.some(a=>a.status==='review');
    const finished=agents.filter(a=>!['queued','running'].includes(a.status)).length;
    const progress=el('progress',{value:finished,max:agents.length,ariaLabel:'Завершено заданий'});
    const partial=agents.some(a=>a.status==='failed')&&agents.some(a=>a.status==='done');
    const title=running?(state.stopping?'Останавливаем команду…':finished===agents.length?'Готовим общий ответ…':`В работе · ${finished} из ${agents.length}`)
      :review?'Проверьте вызовы':partial?'Есть частичные результаты':labels[status];
    const provider=state.provider;
    const active=ready&&provider.kind===config.kind&&provider.base_url===config.base_url&&
      Object.keys(tiers).every(tier=>provider.models[tier]===config.models[tier]);
    const pendingUsage=state.error==='usage_pending'||agents.some(a=>a.error==='usage_pending');
    const canSend=!running&&!review&&status!=='cancelled'&&active&&!pendingUsage;
    const controls=row();
    const header=panel(div('row spread',el('h2',{role:'status'},title),controls),div('team-text',state.goal),div('track',progress),muted(tokens(state)));
    if(state.stopping)header.append(muted('Новые запросы остановлены. Ждём учёта токенов за уже отправленные запросы.'));
    header.append(muted(`${provider.kind} · ${provider.base_url}`));
    if(!active)header.append(div('warn','Для продолжения восстановите исходные настройки моделей.'));
    if(state.error)header.append(div('failure',error(Error(state.error))));
    if(goal)header.append(muted('Новая цель ждёт. Завершите текущую работу и создайте другую команду.'));
    const cards=div('team-grid');
    root.replaceChildren(header,cards);
    if(state.answer)root.append(panel(h('Общий ответ'),el('div',{id:'team-answer',className:'team-text'},state.answer)));
    for(const [index,agent] of agents.entries()){
      const card=div('panel stack team-agent',div('row spread',el('h3',{},agent.role),div('pill',labels[agent.status])),
        muted(`${agent.tier.toUpperCase()} · ${provider.models[agent.tier]} · ${tokens(agent)}`),div('team-text muted',agent.task));
      card.dataset.status=agent.status;
      if(agent.text){
        if(['queued','running','failed','cancelled'].includes(agent.status))card.append(muted('Предыдущий ответ'));
        card.append(div('rule team-text',agent.text));
      }
      if(agent.error)card.append(div('failure',error(Error(agent.error))));
      if(agent.result!=null)card.append(el('strong',{},'Результат инструмента'),pre(agent.result));
      if(!running&&agent.proposal)card.append(approval(id,index,agent.proposal));
      if(canSend)card.append(followup(state,agent,index));
      cards.append(card);
    }
    if(canSend&&agents.some(a=>a.text&&a.status!=='failed'))root.append(synthesis(state));
    if(running){
      const cancel=action('Остановить',async()=>{
        clearTimeout(timer);
        try{show(await api('team.cancel',{id}))}catch(e){schedule();throw e}
      },'team-cancel','danger');
      if(!state.stopping)controls.append(cancel);
      function schedule(){
        timer=setTimeout(async()=>{
          if(!view.isConnected)return;
          try{
            const next=await api('team.status',{});
            if(header.isConnected&&!root.disabled)show(next);
          }catch(e){
            if(header.isConnected&&!root.disabled)header.append(div('failure',error(e)),button('Обновить статус',()=>go('team')));
          }
        },1000);
      }
      schedule();
    }else if(!review){
      controls.append(action('Новая команда',async()=>{
        if(!confirm('Очистить текущую команду и её результаты?'))return;
        await api('team.clear',{id});collection=null;drafts.length=0;setup();if(view.isConnected)window.scrollTo(0,0);
      },'team-clear'));
    }
  }
  show(await api('team.status',{}));
}
