export async function renderAgent(view,{api,el,row,div,stack,panel,button,field,input,select,h,muted,toast,go,explain,config},goal=''){
  const root=el('fieldset',{className:'agent stack',ariaLabel:'Агент'});
  view.append(root);
  const ready=config?.configured&&!config.blocked&&config.allow_public&&(config.kind==='local'||config.has_key);
  const check=(box,label)=>el('label',{className:'check'},box,label);
  const checkbox=(id='')=>el('input',{id,type:'checkbox',autocomplete:'off'});
  const pre=value=>el('pre',{className:'review'},typeof value==='string'?value:JSON.stringify(value,null,2));
  const messages={
    step_limit:'Достигнут лимит шагов. Для ответа не хватило данных.',
    repeated_call:'Модель повторила тот же запрос. Повторный вызов остановлен.',
    missing_evidence:'В ответе нет нужных ссылок на результаты. Проверьте шаги ниже.',
    invalid_grant:'Проверьте разрешения: до 8 точных наборов аргументов в виде JSON-объектов, без шаблонов.',
    agent_expired:'Срок подтверждения истёк. Обновите статус.',
    agent_exists:'Уже есть задание. Откройте раздел «Агент» заново.',
    invalid_request:'Проверьте цель, лимиты и выбор инструментов.',
    tool_reported_error:'Инструмент сообщил об ошибке. Диагностика скрыта. Этот шаг нельзя использовать как подтверждение.',
    uncertain_result:'Вызов мог выполниться. Проверьте результат у исполнителя, прежде чем повторять действие.',
    agent_failed:'Не удалось завершить задание. Проверьте ход работы.',
    disabled:'Инструмент отключён. Проверьте доступ в проекте или расширениях.',
    too_large:'Сократите текст или число инструментов.'};
  const error=code=>messages[code]||explain(Error(code));
  const labels={running:'В работе',review:'Подтвердите вызов',share:'Проверьте результат',done:'Готово',
    failed:'Ошибка',cancelled:'Остановлено',sent:'Передано модели',rejected:'Отклонено'};
  let timer;
  function action(op,title,data,cls=''){
    const control=button(title,async()=>{
      const args=data();
      if(!args)return;
      clearTimeout(timer);root.disabled=true;
      try{
        const next=await api('agent.'+op,args);
        if(!view.isConnected)return;
        if(op==='start')goal='';
        if(op==='clear')await setup();else show(next);
        window.scrollTo(0,0);
      }catch(e){
        if(!view.isConnected)return;
        toast(error(e.message));
        if(op!=='start'&&!(op==='share'&&['invalid_request','too_large','busy'].includes(e.message))){
          control.disabled=true;
          control.after(button('Обновить статус',()=>go('agent',goal)));
        }
      }finally{root.disabled=false}
    },cls);
    control.id=op==='start'?'agent-run':'agent-'+op;
    return control;
  }
  async function setup(){
    if(!ready)return root.replaceChildren(panel(h('Подключите модель'),muted('Нужна модель с поддержкой инструментов и разрешением на публичные сообщения.'),row(button('Настроить модель',()=>go('models'),'primary'))));
    const {kind,base_url,models}=config,local=kind==='local';
    const target=el('textarea',{id:'agent-goal',rows:3,value:goal,placeholder:'Например, найди последний сбой сборки и объясни причину.'});
    const tier=select('agent-tier',Object.fromEntries(['t1','t2','t3'].map(t=>[t,`${t.toUpperCase()} · ${models[t]}`])));
    tier.value='t2';
    const steps=input('agent-steps','number',4),limit=input('agent-output','number',config.max_output);
    steps.min=limit.min=1;steps.max=8;limit.max=config.max_output;
    const tools=div('agent-tools stack'),schemas=stack(),choices=[],host=input('agent-host','text','web');
    const consent=checkbox('agent-consent'),statement=el('span'),permit=check(consent,statement);
    const itemFor=({item})=>item.builtin==='memory'?{...item,host:host.value}:item;
    let selected=[];
    function add(item,label,source,allowGrant=true){
      const box=checkbox(),extra=div('agent-extra stack');
      extra.hidden=true;
      if(source)extra.append(muted(source));
      if(item.builtin==='memory')extra.append(field('Хост памяти',host));
      let auto;
      if(local&&allowGrant&&(!item.builtin||item.builtin==='memory')){
        auto=el('textarea',{className:'agent-auto',rows:2,spellcheck:false,autocomplete:'off',
          placeholder:item.project?(item.tool==='file_search'?'[{"query":"TODO"}]':item.tool.startsWith('git_')?'[{}]':'[{"path":"README.md"}]'):item.builtin?'[{"query":"релиз"}]':'[{"text":"runs"},{"text":"logs"}]'});
        extra.append(field('Без подтверждения · точные аргументы в массиве JSON',auto),
          muted('Пусто — спрашивать каждый раз. До 8 наборов на задание, без шаблонов. Локальная модель получит результаты целиком.'));
      }
      choices.push({box,item,auto});
      box.onchange=()=>{
        extra.hidden=!box.checked;
        if(auto&&!box.checked)auto.value='';
        catalog();
      };
      tools.append(div('agent-tool stack',check(box,label),extra));
    }
    const {servers,project}=await api('ext.list');
    for(const entry of project)add(entry.item,entry.label,'',entry.auto);
    add({builtin:'memory'},'Найти публичную заметку');
    add({builtin:'tasks'},'Посмотреть задачи Core');
    add({builtin:'start'},'Запустить задачу по готовому плану');
    for(const s of servers.filter(s=>s.enabled))for(const t of s.tools){
      add({name:s.name,revision:s.revision,tool:t.name},`${s.name} / ${t.name}`,`${s.transport} · ${s.url}`);
    }
    function reset(){
      consent.checked=false;
      const auto=selected.some(c=>c.auto?.value.trim());
      statement.textContent=`Цель и выбранные схемы публичны. Разрешаю отправить их модели ${models[tier.value]} на ${base_url}.`+
        (auto?' Разрешаю без подтверждения выполнить вызовы с указанными аргументами и передать их публичные результаты целиком этой локальной модели.':'');
    }
    async function catalog(){
      const picked=choices.filter(c=>c.box.checked);
      selected=picked;reset();consent.disabled=true;
      if(!picked.length)return schemas.replaceChildren();
      schemas.replaceChildren(muted('Загружаем схемы…'));
      try{
        const specs=await api('ext.catalog',{items:picked.map(itemFor)});
        if(picked!==selected)return;
        schemas.replaceChildren(el('strong',{},'Схемы для модели'),pre(specs));
        consent.disabled=false;
      }catch(e){
        if(picked===selected)schemas.replaceChildren(div('failure',error(e.message)),row(button('Повторить',catalog)));
      }
    }
    function launch(){
      if(!target.value.trim()){target.focus();return toast('Укажите цель задания.')}
      if(!steps.reportValidity()||!limit.reportValidity())return;
      if(!selected.length)return toast('Выберите инструмент для задания.');
      const grants=[];
      for(const [index,{item,auto}] of selected.entries()){
        if(item.builtin==='memory'&&!host.reportValidity())return;
        if(!auto?.value.trim())continue;
        try{
          const list=JSON.parse(auto.value,(_,value)=>{
            if(typeof value==='number'&&(!Number.isFinite(value)||Number.isInteger(value)&&!Number.isSafeInteger(value)))throw Error();
            return value;
          });
          if(!Array.isArray(list)||!list.length||grants.length+list.length>8||JSON.stringify(list).includes('*'))throw Error();
          for(const args of list){
            if(!args||typeof args!=='object'||Array.isArray(args))throw Error();
            grants.push({index,arguments:args});
          }
        }catch{auto.focus();return toast(messages.invalid_grant)}
      }
      if(consent.disabled||!consent.checked){consent.focus();return toast('Подтвердите передачу публичных данных.')}
      consent.checked=false;
      return {goal:target.value,tier:tier.value,destination:{kind,base_url,model:models[tier.value]},
        max_output:limit.valueAsNumber,steps:steps.valueAsNumber,class:'public',selected:selected.map(itemFor),grants};
    }
    const form=stack(panel(field('Цель задания',target),div('agent-options',field('Модель',tier),field('Токенов на ответ',limit),field('Шагов · 1–8',steps))),
      panel(h('Инструменты на это задание'),muted('По умолчанию вы решаете, выполнять ли каждый вызов и что передать модели.'),tools,schemas),
      panel(permit,row(action('start','Запустить агента',launch,'primary'))));
    form.oninput=e=>{if(e.target!==consent)reset()};
    root.replaceChildren(form);catalog();
  }
  function decision({id,ticket,status,events,destination}){
    const event=events.at(-1),request=()=>({id,ticket});
    const card=panel(h(`[${events.length}] ${event.label}`));
    if(status==='review'){
      card.append(muted('Аргументы для инструмента'),pre(event.arguments));
      if(event.plan)card.append(el('strong',{},'План запуска'),pre(event.plan));
      card.append(muted('Попытка расходует один вызов из бюджета Core. Перед отправкой результата модели вы сможете его изменить.'),
        row(action('approve','Выполнить один раз',request,'primary'),action('reject','Отклонить',request)));
    }else{
      const draft=el('textarea',{id:'agent-result',rows:6,value:event.result,autocomplete:'off',spellcheck:false});
      const consent=checkbox('agent-public');
      draft.oninput=()=>consent.checked=false;
      function share(){
        if(!draft.value.trim()){draft.focus();return toast('Оставьте фрагмент для модели или остановите задание.')}
        if(!consent.checked){consent.focus();return toast('Подтвердите отправку публичного фрагмента.')}
        consent.checked=false;
        return {id,ticket,text:draft.value,class:'public'};
      }
      card.append(muted('Оставьте только публичный фрагмент без личных данных и посторонних инструкций. В следующих запросах модель снова получит аргументы и все одобренные фрагменты этого задания.'),
        field('Текст для модели',draft),check(consent,`Текст публичный. Разрешаю передать его модели ${destination.model} на ${destination.base_url}.`),
        row(action('share','Передать и продолжить',share,'primary')));
    }
    return card;
  }
  function evidence(event,index){
    const body=stack(muted('Аргументы'),pre(event.arguments));
    if(event.plan)body.append(muted('План запуска'),pre(event.plan));
    if(event.result!=null&&event.result!==event.shared)body.append(muted('Исходный результат'),pre(event.result));
    if(event.shared!=null)body.append(muted('Передано модели'),pre(event.shared));
    if(event.error)body.append(div('failure',error(event.error)));
    const summary=el('summary',{},`[${index+1}] ${event.label}`,el('span',{className:'muted'},
      `${event.auto?'Автовызов':'Вручную'} · ${event.error?'Ошибка инструмента':labels[event.status]}`));
    if(event.shared)summary.append(el('span',{className:'agent-excerpt'},event.shared));
    return el('details',{className:'agent-event'},summary,body);
  }
  function show(state){
    if(!view.isConnected)return;
    const {id,status,destination,events,steps,tokens}=state;
    const running=status==='running',waiting=status==='review'||status==='share';
    const controls=row();
    if(running||waiting){
      if(!state.stopping)controls.append(action('cancel','Остановить',()=>({id}),'danger'));
    }else controls.append(action('clear','Очистить и начать заново',()=>({id})));
    const title=state.stopping&&running?'Останавливаем…':labels[status];
    const header=panel(div('row spread',el('h2',{role:'status'},title),controls),div('agent-text',state.goal),
      div('row spread',muted(`Шаги: ${events.length} из ${steps}`),muted(`Токены: ${tokens.toLocaleString('ru-RU')}`)),
      div('track',el('progress',{value:events.length,max:steps,ariaLabel:'Шаги с инструментами'})),
      muted(`${state.tier.toUpperCase()} · ${destination.model} · ${destination.base_url} · до ${state.max_output} токенов на ответ`));
    if(state.error)header.append(div('failure',error(state.error)));
    if(state.notice)header.append(div('warn',error(state.notice)));
    if(goal)header.append(muted('Новая цель ждёт. Завершите текущее задание и нажмите «Очистить и начать заново».'));
    root.replaceChildren(header);
    if(waiting)root.append(decision(state));
    if(state.answer)root.append(panel(h('Ответ агента'),el('div',{id:'agent-answer',className:'agent-text'},state.answer),
      muted('Номера в скобках указывают на шаги ниже. Сверьте выводы модели с переданными данными.')));
    const history=waiting?events.slice(0,-1):events;
    if(history.length)root.append(panel(h('Ход работы'),...history.map(evidence)));
    if(!running)return;
    async function poll(){
      if(!header.isConnected)return;
      try{
        const next=await api('agent.status',{});
        if(!header.isConnected||root.disabled)return;
        if(!next)return await setup();
        if(JSON.stringify(next)===JSON.stringify(state))timer=setTimeout(poll,600);
        else show(next);
      }catch(e){
        if(header.isConnected&&!root.disabled)header.append(div('failure',error(e.message)),row(button('Обновить статус',()=>go('agent',goal))));
      }
    }
    timer=setTimeout(poll,600);
  }
  const state=await api('agent.status',{});
  if(state)show(state);else await setup();
}
