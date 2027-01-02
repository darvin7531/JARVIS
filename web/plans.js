import {agentError} from './agent.js';
import {jobPermissions} from './jobs.js';

export async function renderPlans(view,ui,link){
  const {api,el,row,div,stack,panel,button,field,input,select,h,muted,toast,go,explain,config}=ui;
  if(!config?.configured||config.blocked||!config.allow_public||config.kind!=='local'){
    view.append(panel(h('Подключите локальную модель'),muted('Для планирования разрешите передачу публичных сообщений.'),
      row(button('Настроить модель',()=>go('models'),'primary'))));
    return;
  }
  const profiles=await api('jobs.profiles');
  const manage=button('К специалистам',()=>go('specialists'),'ghost');
  if(profiles.length<2){
    view.append(panel(h('Нужны два специалиста'),muted('Создайте хотя бы два профиля с разными ролями.'),row(manage)));
    return;
  }
  const root=el('fieldset',{className:'agent plans',ariaLabel:'Планы'});
  const goal=el('textarea',{id:'plan-goal',rows:3,placeholder:'Что нужно получить в итоге?',autocomplete:'off'});
  const tier=select('plan-tier',Object.fromEntries(['t1','t2','t3'].map(t=>[t,`${t.toUpperCase()} · ${config.models[t]}`])));
  tier.value='t2';
  const limit=input('plan-output','number',Math.min(1024,config.max_output));
  limit.min=1;limit.max=config.max_output;limit.required=true;
  const checkbox=id=>el('input',{id,type:'checkbox',autocomplete:'off'});
  const check=(box,label)=>el('label',{className:'check'},box,label);
  const {project}=await api('ext.list');
  const available=project.filter(({item:{tool}})=>tool.startsWith('file_')||tool.startsWith('git_')||tool==='terminal_run');
  const roles=stack(div('row spread',h('Специалисты'),manage),muted('Выберите от 2 до 6 ролей. Координатор может задействовать не все.'));
  const choices=profiles.map((p,i)=>{
    const box=checkbox('plan-role-'+i),tools=[],options=div('plan-tools stack');
    const full=p.active>=p.capacity,over=p.max_output>config.max_output;
    box.ariaLabel=p.role;
    roles.append(el('div',{className:'plan-role stack',role:'group',ariaLabel:p.role},
      div('plan-choice',check(box,p.role),muted(full?'Очередь заполнена':over?
        `Снизьте лимит профиля до ${config.max_output}`:`${p.tier.toUpperCase()} · до ${p.max_output} токенов`)),options));
    function tool({item,label,auto}){
      const pick=checkbox(`plan-tool-${i}-${item.tool||item.builtin}`);
      const line=div('agent-tool stack',check(pick,label));
      let args;
      if(auto){
        const example=item.builtin||item.tool==='file_search'?'[{"query":"релиз"}]':item.tool.startsWith('git_')?
          '[{}]':item.tool==='file_list'?'[{"path":"."}]':'[{"path":"README.md"}]';
        args=el('textarea',{className:'agent-auto',rows:2,spellcheck:false,autocomplete:'off',placeholder:'Пример: '+example});
        const extra=field('Пустое поле — подтверждать каждый вызов. Для автоматического чтения укажите аргументы в массиве JSON.',args);
        extra.hidden=true;
        pick.oninput=()=>{
          extra.hidden=!pick.checked;
          if(extra.hidden)args.value='';
        };
        line.append(extra);
      }
      tools.push({pick,item,args});
      return line;
    }
    if(p.host)options.append(tool({item:{builtin:'memory',host:p.host},label:'Память · '+p.host,auto:true}));
    if(available.length)options.append(el('details',{},el('summary',{},'Инструменты проекта'),
      div('agent-tools stack',...available.map(tool))));
    if(tools.length)options.append(muted(`Лимит вызовов: ${p.steps}`));
    options.hidden=true;
    box.oninput=()=>{
      options.hidden=!box.checked;
      if(options.hidden)for(const {pick} of tools){
        pick.checked=false;
        pick.oninput?.();
      }
    };
    return {profile:p,box,tools};
  });
  const consent=checkbox('plan-consent'),statement=el('span');
  const build=button('Составить план',prepare,'primary');build.id='plan-build';
  let guide;
  const host=input('plan-host','text','web'),matches=stack(),review=stack();
  const suggest=button('Подобрать навык',search);suggest.id='plan-suggest';
  const experience=el('details',{id:'plan-experience'},el('summary',{},'Опыт прошлых заданий · необязательно'),
    stack(muted('Поиск по именам и описаниям активных навыков без обращения к модели.'),
      field('Хост навыков',host),row(suggest),matches));
  const form=panel(h('Новый план'),field('Публичная цель',goal),experience,review,
    div('two',field('Координатор',tier),field('Токенов на ответ',limit)),roles,
    check(consent,statement),row(build));
  const preview=panel();preview.id='plan-preview';
  root.append(form,preview);view.append(root);
  const picked=()=>choices.filter(c=>c.box.checked);
  function reset(){
    const selected=picked();
    for(const {box,profile:p} of choices)box.disabled=p.active>=p.capacity||p.max_output>config.max_output||(!box.checked&&selected.length>=6);
    consent.checked=false;
    consent.disabled=selected.length<2||!goal.value.trim()||!limit.validity.valid;
    suggest.disabled=!goal.value.trim()||!host.value.trim();
    const data=guide?'публичную цель, названия выбранных ролей и проверенный текст навыка':'публичную цель и названия выбранных ролей';
    statement.textContent=`Разрешаю отправить ${data} координатору ${config.models[tier.value]} на ${config.base_url} только для составления плана.`;
    build.disabled=true;
    preview.replaceChildren(h('Как работает план'),
      muted('Координатор предложит задания и укажет, какие можно выполнять параллельно. Перед запуском вы проверите каждый шаг.'),
      div('notice','По умолчанию специалисты работают только с текстом. Выбранные инструменты не видны координатору при планировании.'));
    const tools=selected.flatMap(c=>c.tools).filter(t=>t.pick.checked);
    if(tools.length)preview.append(muted('В очереди вы подтверждаете вызов и выбираете, какой фрагмент передать специалисту и координатору.'));
    if(tools.some(t=>t.args))preview.append(muted('Для автоматического чтения укажите до 8 точных наборов аргументов на роль, без шаблонов. Специалист и координатор получат результат целиком.'));
  }
  form.oninput=e=>{
    if(e.target===host||e.target===goal)clearGuide();
    else if(e.target!==consent)reset();
  };
  consent.onchange=()=>build.disabled=!consent.checked;
  reset();

  function clearGuide(){
    guide=undefined;matches.replaceChildren();review.replaceChildren();reset();
  }
  async function search(){
    clearGuide();root.disabled=true;
    try{
      const owner=host.value.trim();
      const list=await api('jobs.suggest',{host:owner,goal:goal.value});
      for(const {name,description,digest} of list){
        matches.append(stack(button('Выбрать: '+name,()=>choose({host:owner,digest},name)),muted(description)));
      }
      if(!list.length)matches.append(muted('Для этой цели нет подходящих активных навыков.'));
    }catch(e){if(view.isConnected)toast(explain(e))}
    finally{root.disabled=false}
  }
  async function choose(ref,name){
    reset();root.disabled=true;
    try{
      const text=await api('ext.instructions',ref);
      guide={...ref,text};
      matches.replaceChildren();
      const remove=button('Убрать навык',clearGuide,'ghost');remove.id='plan-remove-guide';
      review.replaceChildren(div('row spread',el('strong',{},name),remove),
        el('pre',{className:'review',id:'plan-guide-text',tabIndex:0},text),
        muted('Проверьте инструкцию. Её получит только координатор при составлении плана. Специалистам передаются задания, но не сам навык.'));
      reset();
    }catch(e){if(view.isConnected)toast(explain(e))}
    finally{root.disabled=false}
  }

  function reference({profile:{id,revision},tools}){
    const items=tools.filter(t=>t.pick.checked),grants=[];
    if(!items.length)return {id,revision};
    for(const [index,{args}] of items.entries()){
      if(!args?.value.trim())continue;
      try{
        const list=JSON.parse(args.value);
        if(!Array.isArray(list)||!list.length||grants.length+list.length>8||JSON.stringify(list).includes('*'))throw Error();
        for(const value of list){
          if(!value||typeof value!=='object'||Array.isArray(value)||Object.values(value).some(v=>typeof v!=='string'))throw Error();
          grants.push({index,arguments:value});
        }
      }catch{
        const group=args.closest('details');
        if(group)group.open=true;
        reset();args.focus();
        preview.prepend(el('div',{className:'failure',role:'alert'},agentError('invalid_grant',explain)));
        return;
      }
    }
    return {id,revision,selected:items.map(t=>t.item),grants};
  }
  async function prepare(){
    if(!consent.checked||consent.disabled||!limit.reportValidity())return;
    const size=new TextEncoder().encode(goal.value).length;
    if(size>4096){goal.focus();return toast(`Сократите цель: ${size} из 4096 байт UTF-8.`)}
    const selected=picked(),refs=[];
    for(const choice of selected){
      const ref=reference(choice);
      if(!ref)return;
      refs.push(ref);
    }
    const destination={kind:'local',model:config.models[tier.value],base_url:config.base_url};
    const request={goal:goal.value,class:'public',tier:tier.value,max_output:limit.valueAsNumber,destination,profiles:refs};
    if(guide)request.guide=guide;
    reset();root.disabled=true;
    preview.replaceChildren(el('h2',{role:'status'},'Координатор составляет план…'));
    try{
      const plan=await api('jobs.plan',request);
      if(view.isConnected)show(plan,selected.map(c=>c.profile),request);
    }catch(e){if(view.isConnected)preview.replaceChildren(div('failure',agentError(e.message,explain)))}
    finally{root.disabled=false}
  }
  function show({ticket,tokens,estimated,nodes,destinations,access},selected,request){
    const target=({model,base_url},tier,max)=>muted(`${tier.toUpperCase()} · ${model} · ${base_url} · до ${max} токенов на ответ`);
    const heading=el('h2',{tabIndex:-1},'Проверьте план');
    const discard=button('Отменить план',()=>{reset();goal.focus()},'ghost');
    preview.replaceChildren(div('row spread',heading,discard),div('agent-text',request.goal),
      muted(`На планирование потрачено токенов: ${tokens}${estimated?' · оценка':''}. Параллельно выполняются до 4 текстовых шагов. Шаги с инструментами идут по очереди.`));
    for(const [i,node] of nodes.entries()){
      const p=selected.find(p=>p.role===node.role);
      const after=node.after.length?(node.after.length===1?'После шага ':'После шагов ')+node.after.join(', '):'Независимый шаг';
      preview.append(div('plan-step stack',div('row spread',el('h3',{},`${i+1}. ${p.role}`),el('strong',{className:'accent'},after)),
        div('agent-text',node.task),target(destinations[i],p.tier,p.max_output),
        div('agent-text',el('strong',{},'Инструкции: '),p.instructions),
        access[i].steps?el('strong',{},`Лимит вызовов: ${access[i].steps}`):muted('Только текст'),
        ...jobPermissions(ui,access[i])));
    }
    const tools=access.some(a=>a.selected.length);
    const auto=access.some(a=>a.grants.length)?checkbox('plan-auto-approve'):null;
    const checkpoints=checkbox('plan-checkpoints'),replan=checkbox('plan-replan');
    const before=select('plan-before',{0:'Без плановой паузы'});
    for(const [i,role] of [...nodes.map(n=>n.role),'Координатор'].entries()){
      if(i)before.append(el('option',{value:i+1},`${i+1}. ${role}`));
    }
    const options=stack(
      muted('При сбое текстового запроса или отклонении доработки можно продолжить шаг вручную до трёх раз. Прерванную работу с инструментами возобновить нельзя.'),
      field('Сделать паузу перед шагом',before),
      muted('Выбранный шаг остановится, когда будут готовы нужные ему ответы. Независимые шаги продолжатся.'),
      check(replan,'Разрешаю координатору предложить другой подход после двух отказов.'),
      muted('Для каждого специалиста это один дополнительный запрос к координатору, одна доработка и проверка. Без смены получателей и вызовов инструментов.'));
    options.hidden=true;
    const approve=checkbox('plan-approve');
    const ready=()=>approve.checked&&(!auto||auto.checked);
    const launch=button('Запустить план',async()=>{
      if(!ready()||root.disabled)return;
      const data={ticket,background:true,class:'public',auto:!!auto};
      if(checkpoints.checked)data.checkpoint={before:Number(before.value),replan:replan.checked};
      root.disabled=true;resetApproval();
      try{
        const jobs=await api('jobs.launch',data);
        if(view.isConnected)go('jobs',jobs.at(-1).id);
      }catch(e){
        if(view.isConnected){reset();preview.prepend(div('failure',explain(e)))}
      }finally{root.disabled=false}
    },'primary');
    function resetApproval(){
      approve.checked=false;
      if(auto)auto.checked=false;
      launch.disabled=true;
    }
    checkpoints.onchange=()=>{
      options.hidden=!checkpoints.checked;
      if(options.hidden){before.value='0';replan.checked=false}
      resetApproval();
    };
    before.onchange=replan.onchange=resetApproval;
    launch.id='plan-launch';launch.disabled=true;
    approve.onchange=()=>launch.disabled=!ready();
    if(auto)auto.onchange=approve.onchange;
    preview.append(div('plan-step stack',el('h3',{},`${nodes.length+1}. Координатор · итог после всех шагов`),
      target(request.destination,request.tier,request.max_output),
      div('agent-text','Координатор проверяет каждый ответ. Он может один раз вернуть его специалисту с замечаниями и проверить повторно. Из всех принятых ответов он составит итог.')),
      div('notice','Специалист получит цель, своё задание, инструкции и ответы только с указанных предыдущих шагов.'+
        (tools?' При проверке и доработке модели используют одобренные данные без новых вызовов.':'')),
      check(checkpoints,'Включить контрольные точки · паузы и продолжение плана'),options,
      muted('План можно запустить один раз в этом сеансе в течение 10 минут. Если измените цель, роли или настройки моделей, составьте план заново.'),
      check(approve,'Данные публичны. Разрешаю передавать цель, задания, инструкции, ответы и замечания указанным локальным моделям, сохранять данные на сервере и продолжать работу после выхода.'+
        (tools?' Разрешаю передать схемы и аргументы каждого инструмента только назначенному специалисту.':'')));
    if(tools)preview.append(muted('Если вызов не разрешён заранее, подтвердите его в очереди и выберите публичный фрагмент для специалиста и координатора.'));
    if(auto)preview.append(check(auto,'Разрешаю без подтверждения выполнить чтение только с указанными выше аргументами и передать публичные результаты целиком соответствующему специалисту и координатору для проверки.'));
    preview.append(row(launch));
    heading.focus();
  }
}
