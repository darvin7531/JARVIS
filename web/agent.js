const messages={
  memory_denied:'Не удалось прочитать заметки. Проверьте раздел «Память» и выбранный хост.',
  step_limit:'Достигнут лимит шагов. Для ответа не хватило данных.',
  repeated_call:'Модель повторила тот же запрос. Повторный вызов остановлен.',
  search_failed:'Поисковик не ответил. Проверьте подключение и адрес поиска.',
  search_empty:'Поисковик не нашёл подходящих страниц.',
  pages_unavailable:'Не удалось прочитать выбранные страницы.',
  unverified:'Страницы не подтвердили ответ на вопрос.',
  conflict:'Источники расходятся. Обе версии и ссылки сохранены в ответе.',
  partial:'Данных хватает только для частичного ответа. Подробности — в результате поиска.',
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
export const agentError=(code,explain)=>messages[code]||explain(Error(code));
export const labels={queued:'В очереди',blocked:'Заблокировано',running:'В работе',review:'Подтвердите вызов',share:'Проверьте результат',done:'Готово',
  checkpoint:'На паузе',failed:'Ошибка',cancelled:'Остановлено',sent:'Передано модели',rejected:'Отклонено'};

function agentFields(el){
  const check=(box,label)=>el('label',{className:'check'},box,label);
  const checkbox=(id='')=>el('input',{id,type:'checkbox',autocomplete:'off'});
  const pre=value=>el('pre',{className:'review'},typeof value==='string'?value:JSON.stringify(value,null,2));
  return {check,checkbox,pre};
}

export const jobTime=at=>at?new Date(at*1000).toLocaleString('ru-RU',{dateStyle:'short',timeStyle:'short'}):'Сразу';

export async function renderAgent(view,ui,goal='',inline=null){
  const {api,el,row,div,stack,panel,button,field,input,select,h,muted,toast,go,explain,config}=ui;
  const root=el('fieldset',{className:'agent stack',ariaLabel:'Агент'});
  view.append(root);
  const ready=config?.configured&&!config.blocked&&config.allow_public&&(config.kind==='local'||config.has_key);
  const {check,checkbox,pre}=agentFields(el);
  const error=code=>agentError(code,explain);
  let timer,resume,generation=0;
  function action(op,title,data,cls=''){
    const control=button(title,async()=>{
      const args=data();
      if(!args)return;
      clearTimeout(timer);generation++;root.disabled=true;
      try{
        const next=await api(args.background?'jobs.add':'agent.'+op,args);
        if(!view.isConnected)return;
        if(args.background)return go('jobs',next[0].id);
        if(op==='start')goal='';
        if(op==='clear')await setup();else show(next);
        if(!inline)window.scrollTo(0,0);
      }catch(e){
        if(!view.isConnected)return;
        toast(error(e.message));
        if(inline){
          resume();
          if(e.message==='busy')return;
        }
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
    const background=checkbox('agent-background');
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
      const line=div('agent-tool stack',check(box,label),extra);
      choices.push({box,item,auto,line});
      box.onchange=()=>{
        extra.hidden=!box.checked;
        if(auto&&!box.checked)auto.value='';
        catalog();
      };
      tools.append(line);
    }
    const {servers,project,browser}=await api('ext.list');
    if(browser)add({builtin:'browser'},'Читать веб-страницы','HTTPS без параметров. Для личного кабинета выберите выдержку из Chromium.');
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
        (auto?' Разрешаю без подтверждения выполнить вызовы с указанными аргументами и передать их публичные результаты целиком этой локальной модели.':'')+
        (background.checked?' Разрешаю сохранить задание и результаты на сервере и выполнять все запуски по расписанию даже после выхода или перезапуска сервера.':'');
    }
    async function catalog(){
      const picked=choices.filter(c=>!c.line.hidden&&c.box.checked);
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
    const at=input('job-at','datetime-local'),count=input('job-count','number',1),interval=input('job-interval','number',3600);
    at.required=false;count.min=1;count.max=12;interval.min=60;interval.max=2592000;
    interval.disabled=true;interval.title='От 60 до 2 592 000 секунд';
    count.oninput=()=>interval.disabled=count.valueAsNumber<=1;
    const dependencies=stack(),schedule=stack(
      muted('Только локальная модель, память и инструменты проекта. Без даты — сразу после выполнения зависимостей. Все запуски — в пределах 90 дней.'),
      row(field('Начало · местное время',at),field('Запусков · 1–12',count),field('Интервал · секунды',interval)),dependencies);
    schedule.hidden=true;
    async function loadDependencies(){
      dependencies.replaceChildren(muted('Загружаем очередь…'));
      try{
        const jobs=(await api('jobs.list')).filter(j=>!['cancelled','failed','blocked'].includes(j.status));
        dependencies.replaceChildren();
        if(!jobs.length)return;
        const list=div('jobs-after stack');
        for(const job of jobs){
          const box=checkbox();box.value=job.id;
          list.append(check(box,`${labels[job.status]} · ${job.goal} · ${jobTime(job.at)}`));
        }
        dependencies.append(el('strong',{},'После успешного завершения · до 8 заданий'),list);
      }catch(e){dependencies.replaceChildren(div('failure',error(e.message)),row(button('Повторить',loadDependencies)))}
    }
    const run=action('start','Запустить агента',launch,'primary');
    background.onchange=()=>{
      schedule.hidden=!background.checked;
      run.textContent=background.checked?'Добавить в очередь':'Запустить агента';
      for(const {item,line} of choices)line.hidden=background.checked&&!item.project&&item.builtin!=='memory';
      if(background.checked&&!dependencies.childElementCount)loadDependencies();
      catalog();
    };
    function timing(){
      if(!at.reportValidity()||!count.reportValidity()||!interval.reportValidity())return;
      const start=at.value?new Date(at.value).getTime()/1000:0,now=Date.now()/1000;
      const n=count.valueAsNumber,seconds=n>1?interval.valueAsNumber:0;
      if((at.value&&!(start>now))||(start||now)+(n-1)*seconds>now+90*86400){
        at.focus();return toast('Выберите будущее время. Последний запуск должен состояться в течение 90 дней.');
      }
      const after=Array.from(dependencies.querySelectorAll('input:checked'),box=>box.value);
      if(after.length>8)return toast('Выберите не более 8 заданий.');
      return {background:true,at:start,count:n,interval:seconds,after};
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
      const plan=background.checked&&timing();
      if(background.checked&&!plan)return;
      if(consent.disabled||!consent.checked){consent.focus();return toast('Подтвердите передачу публичных данных.')}
      consent.checked=false;
      const task={goal:target.value,tier:tier.value,destination:{kind,base_url,model:models[tier.value]},
        max_output:limit.valueAsNumber,steps:steps.valueAsNumber,class:'public',selected:selected.map(itemFor),grants};
      return plan?{task,...plan}:task;
    }
    const form=stack(panel(field('Цель задания',target),div('agent-options',field('Модель',tier),field('Токенов на ответ',limit),field('Шагов · 1–8',steps)),
      local?check(background,'Запустить в фоне · очередь и расписание'):muted('Для фоновых поручений в облаке откройте «Настройки → Автономность» и используйте чат.'),schedule),
      panel(h('Инструменты на это задание'),muted('По умолчанию вы решаете, выполнять ли каждый вызов и что передать модели.'),tools,schemas),
      panel(permit,row(run)));
    form.oninput=e=>{if(e.target!==consent)reset()};
    root.replaceChildren(form);catalog();
  }
  function show(state){
    if(!view.isConnected)return;
    if(inline&&state.id!==inline.state.id)return inline.finish(null);
    const {id,status,ticket}=state;
    const running=status==='running',waiting=status==='review'||status==='share';
    const controls=row();
    if(running||waiting){
      if(!state.stopping)controls.append(action('cancel','Остановить',()=>({id}),'danger'));
    }else if(inline)return inline.finish(state);
    else controls.append(action('clear','Очистить и начать заново',()=>({id})));
    const [header,...rest]=agentPanels(ui,state,action,()=>({id,ticket}),controls,goal);
    root.replaceChildren(header,...rest);
    if(inline&&waiting)rest[0].scrollIntoView({block:'nearest'});
    if(!running&&!inline)return;
    const snapshot=running?JSON.stringify(state):null;
    let failure;
    resume=(delay=waiting?4000:600)=>{timer=setTimeout(poll,delay)};
    async function poll(){
      if(!header.isConnected)return;
      if(waiting&&document.hidden)return resume();
      const current=generation;
      const stale=()=>!header.isConnected||current!==generation;
      try{
        const next=await api('agent.status',{});
        if(stale())return;
        failure?.remove();
        if(!next)return inline?inline.finish(null):await setup();
        // Keep edited excerpts and consent while the same decision is pending.
        if(waiting?next.id===id&&next.status===status&&next.ticket===ticket:JSON.stringify(next)===snapshot)resume();
        else show(next);
      }catch(e){
        if(stale())return;
        if(!inline)return header.append(div('failure',error(e.message)),row(button('Обновить статус',()=>go('agent',goal))));
        if(!failure?.isConnected)header.append(failure=div('failure'));
        failure.textContent=error(e.message);
        resume(4000);
      }
    }
    resume();
  }
  const state=inline?inline.state:await api('agent.status',{});
  if(state)show(state);else await setup();
}

export function agentPanels({el,div,stack,panel,h,row,field,muted,toast,explain},state,action,request,controls,goal=''){
  const {status,destination,events,steps,tokens}=state;
  const coordinator=state.brief?.coordinator?.destination;
  const running=status==='running',waiting=status==='review'||status==='share';
  const error=code=>agentError(code,explain);
  const {check,checkbox,pre}=agentFields(el);
  function decision(){
    const event=events.at(-1);
    const card=panel(h(`[${events.length}] ${event.label}`));
    if(coordinator){card.id='plan-decision';card.tabIndex=-1}
    if(event.check)card.append(muted('Что проверяет агент'),el('strong',{},event.check));
    if(event.source)card.append(muted('Источник · адрес не передаётся модели автоматически'),pre(event.source),
      muted('Оставьте один непрерывный фрагмент страницы. После передачи модель оценит данные и ответит или предложит новый поиск.'));
    if(status==='review'){
      const page=event.name==='browser';
      if(event.check)card.append(muted('Запрос поисковику'),pre(JSON.parse(event.arguments).query));
      else card.append(muted(page?'Адрес страницы':'Аргументы для инструмента'),pre(page?JSON.parse(event.arguments).url:event.arguments));
      if(event.plan)card.append(el('strong',{},'План запуска'),pre(event.plan));
      if(event.needs_tab){
        card.append(muted(event.read_failed?
          'Не удалось прочитать страницу без входа. Добавьте выдержку из вкладки — повторного запроса и списания не будет.':
          'Сервер не откроет личный кабинет. Выберите текст в своей вкладке. На это уйдёт один вызов инструмента.'));
      }else{
        card.append(muted(page?'Сервер прочитает страницу без cookies и паролей. Любой способ чтения стоит один вызов. Вы решите, какой текст передать модели.':
          event.name==='web_search'?'Поиск и до трёх чтений. Вы сами решите, какую часть результата передать модели.':
          'Попытка расходует один вызов из бюджета Core. Перед отправкой результата модели вы сможете его изменить.'),
          row(action('approve',page?'Прочитать без входа':'Выполнить один раз',request,'primary'),action('reject',page?'Отменить задание':'Отклонить',request)));
      }
      if(page&&state.ticket){
        const source=el('textarea',{id:'browser-excerpt',rows:4,maxLength:8000,autocomplete:'off',spellcheck:false});
        const use=action('approve','Использовать выдержку',()=>({ ...request(),excerpt:source.value.trim() }));
        use.id='browser-use';
        use.disabled=true;
        source.oninput=()=>{
          const text=source.value.trim();
          use.disabled=!text||new TextEncoder().encode(text).length>16384;
        };
        const details=el('details',{},el('summary',{},'Из моей вкладки Chromium'),stack(
          muted('Откройте расширение JARVIS здесь, затем на странице в другой вкладке. Выделите текст и нажмите «Вставить в JARVIS».'),
          field('Выдержка из вкладки',source),
          muted('Панель получит только выдержку, без загрузки страницы. Модель пока ничего не получит.'),row(use)));
        details.open=!!event.needs_tab;
        details.dataset.browserRequest=JSON.parse(event.arguments).url;
        details.dataset.browserId=state.id+':'+events.length;
        card.append(details);
      }
    }else{
      const draft=el('textarea',{id:'agent-result',rows:6,value:event.result,autocomplete:'off',spellcheck:false});
      const consent=checkbox('agent-public');
      draft.oninput=()=>consent.checked=false;
      function share(){
        if(!draft.value.trim()){draft.focus();return toast('Оставьте фрагмент для модели или остановите задание.')}
        if(event.source&&!event.result.includes(draft.value))return toast('Выберите текст без изменений из исходной страницы.');
        if(!consent.checked){consent.focus();return toast('Подтвердите отправку публичного фрагмента.')}
        consent.checked=false;
        return {...request(),text:draft.value,class:'public'};
      }
      const recipients=state.specialist?.cloud?`облачной модели ${destination.model} на ${destination.base_url} для решения и проверки в фоне`:coordinator?
        `специалисту «${state.specialist.role}» (${destination.model} на ${destination.base_url}) и координатору для проверки (${coordinator.model} на ${coordinator.base_url})`:
        `модели ${destination.model} на ${destination.base_url}`;
      card.append(muted('Оставьте только публичный фрагмент без личных данных и посторонних инструкций. '+(state.specialist?.cloud?
        'Выбранная модель получит аргументы вызова и одобренные фрагменты в рамках этого поручения.':coordinator?
        'Аргументы вызова получит только специалист. Одобренные фрагменты могут повторно использоваться при проверке и доработке.':
        'В следующих запросах модель снова получит аргументы и все одобренные фрагменты этого задания.')),
        field('Текст для модели',draft),check(consent,`Текст публичный. Разрешаю передать его ${recipients}.`),
        row(action('share','Передать и продолжить',share,'primary')));
    }
    return card;
  }
  function evidence(event,index){
    const body=stack(muted('Аргументы'),pre(event.arguments));
    if(event.plan)body.append(muted('План запуска'),pre(event.plan));
    if(event.result!=null&&event.result!==event.shared)body.append(muted('Исходный результат'),pre(event.result));
    if(event.shared!=null)body.append(muted(coordinator?'Фрагмент для специалиста и координатора':'Передано модели'),pre(event.shared));
    if(event.error)body.append(div('failure',error(event.error)));
    const summary=el('summary',{},`[${index+1}] ${event.label}`,el('span',{className:'muted'},
      `${event.auto?'Автовызов':'Вручную'} · ${event.error?'Ошибка инструмента':labels[event.status]}`));
    if(event.shared)summary.append(el('span',{className:'agent-excerpt'},event.shared));
    return el('details',{className:'agent-event'},summary,body);
  }
  const title=state.stopping&&running?'Останавливаем…':labels[status];
  const header=panel(div('row spread',el('h2',{role:'status'},title),controls),div('agent-text',state.goal),
    div('row spread',steps?muted(`Шаги: ${events.length} из ${steps}`):null,muted(`Токены: ${tokens.toLocaleString('ru-RU')}${state.estimated?' · оценка':''}`)),
    steps?div('track',el('progress',{value:events.length,max:steps,ariaLabel:'Шаги с инструментами'})):null,
    state.lookup?muted('Поиск без модели. Результат — в исходном чате.'):muted(`${state.tier.toUpperCase()} · ${destination.model} · ${destination.base_url}${state.max_output?' · до '+state.max_output+' токенов на ответ':''}`));
  if(state.unsaved)header.append(div('warn','Ответ не сохранён. Скопируйте его до следующего запуска.'));
  if(state.error)header.append(div('failure',error(state.error)));
  if(state.notice)header.append(div('warn',error(state.notice)));
  if(goal)header.append(muted('Новая цель ждёт. Завершите текущее задание и нажмите «Очистить и начать заново».'));
  const cards=[header];
  if(waiting)cards.push(decision());
  if(state.answer)cards.push(panel(h('Ответ агента'),el('div',{id:'agent-answer',className:'agent-text'},state.answer),
    steps?muted('Номера в скобках указывают на шаги ниже. Сверьте выводы модели с переданными данными.'):null));
  const history=waiting?events.slice(0,-1):events;
  if(history.length)cards.push(panel(h('Ход работы'),...history.map(evidence)));
  return cards;
}
