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
  const choices=profiles.map((profile,i)=>({profile,box:checkbox('plan-role-'+i)}));
  const roles=stack(div('row spread',h('Специалисты'),manage),muted('Выберите от 2 до 6 ролей. Координатор может задействовать не все.'));
  for(const {profile:p,box} of choices){
    const full=p.active>=p.capacity,over=p.max_output>config.max_output;
    box.ariaLabel=p.role;
    roles.append(div('plan-choice',check(box,p.role),muted(full?'Очередь заполнена':over?
      `Снизьте лимит профиля до ${config.max_output}`:`${p.tier.toUpperCase()} · до ${p.max_output} токенов`)));
  }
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
  const picked=()=>choices.filter(c=>c.box.checked).map(c=>c.profile);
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
      div('notice','Только текст. Память и инструменты отключены даже для профилей с доступом к ним.'));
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

  async function prepare(){
    if(!consent.checked||consent.disabled||!limit.reportValidity())return;
    const size=new TextEncoder().encode(goal.value).length;
    if(size>4096){goal.focus();return toast(`Сократите цель: ${size} из 4096 байт UTF-8.`)}
    const selected=picked();
    const destination={kind:'local',model:config.models[tier.value],base_url:config.base_url};
    const request={goal:goal.value,class:'public',tier:tier.value,max_output:limit.valueAsNumber,destination,
      profiles:selected.map(({id,revision})=>({id,revision}))};
    if(guide)request.guide=guide;
    reset();root.disabled=true;
    preview.replaceChildren(el('h2',{role:'status'},'Координатор составляет план…'));
    try{
      const plan=await api('jobs.plan',request);
      if(view.isConnected)show(plan,selected,request);
    }catch(e){if(view.isConnected)preview.replaceChildren(div('failure',explain(e)))}
    finally{root.disabled=false}
  }
  function show({ticket,tokens,nodes,destinations},selected,request){
    const target=({model,base_url},tier,max)=>muted(`${tier.toUpperCase()} · ${model} · ${base_url} · до ${max} токенов на ответ`);
    const heading=el('h2',{tabIndex:-1},'Проверьте план');
    const discard=button('Отменить план',()=>{reset();goal.focus()},'ghost');
    preview.replaceChildren(div('row spread',heading,discard),div('agent-text',request.goal),
      muted(`На планирование потрачено токенов: ${tokens}. Одновременно могут работать до 4 специалистов.`));
    for(const [i,node] of nodes.entries()){
      const p=selected.find(p=>p.role===node.role);
      const after=node.after.length?(node.after.length===1?'После шага ':'После шагов ')+node.after.join(', '):'Независимый шаг';
      preview.append(div('plan-step stack',div('row spread',el('h3',{},`${i+1}. ${p.role}`),el('strong',{className:'accent'},after)),
        div('agent-text',node.task),target(destinations[i],p.tier,p.max_output),
        div('agent-text',el('strong',{},'Инструкции: '),p.instructions)));
    }
    const approve=checkbox('plan-approve');
    const launch=button('Запустить план',async()=>{
      if(!approve.checked||root.disabled)return;
      root.disabled=true;approve.checked=false;launch.disabled=true;
      try{
        const jobs=await api('jobs.launch',{ticket,background:true,class:'public'});
        if(view.isConnected)go('jobs',jobs.at(-1).id);
      }catch(e){
        if(view.isConnected){reset();preview.prepend(div('failure',explain(e)))}
      }finally{root.disabled=false}
    },'primary');
    launch.id='plan-launch';launch.disabled=true;
    approve.onchange=()=>launch.disabled=!approve.checked;
    preview.append(div('plan-step stack',el('h3',{},`${nodes.length+1}. Координатор · итог после всех шагов`),
      target(request.destination,request.tier,request.max_output),
      div('agent-text','Координатор проверяет каждый ответ. Он может один раз вернуть его специалисту с замечаниями и проверить повторно. Из всех принятых ответов он составит итог.')),
      div('notice','Специалист получит цель, своё задание, инструкции и ответы только с указанных предыдущих шагов. Только текст, без памяти и инструментов.'),
      muted('План можно запустить один раз в этом сеансе в течение 10 минут. После изменения параметров составьте его заново.'),
      check(approve,'Данные публичны. Разрешаю передавать цель, задания, инструкции, ответы и замечания указанным локальным моделям, сохранять данные на сервере и продолжать работу после выхода.'),row(launch));
    heading.focus();
  }
}
