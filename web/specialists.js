export async function renderSpecialists(view,ui,link){
  const {api,el,row,div,stack,panel,button,field,input,select,h,muted,toast,go,explain,config}=ui;
  const profiles=await api('jobs.profiles');
  const ready=config.configured&&!config.blocked&&config.allow_public&&config.kind==='local';
  const root=el('fieldset',{className:'specialists',ariaLabel:'Специалисты'}),library=panel();
  const goal=el('textarea',{id:'assignment-goal',rows:3,placeholder:'Что нужно получить в итоге?',autocomplete:'off'});
  const draft=link&&el('textarea',{id:'assignment-source',rows:5,value:link.text,autocomplete:'off',spellcheck:false});
  const route=[],review=stack(),statement=el('span'),consent=el('input',{id:'assignment-consent',type:'checkbox',autocomplete:'off'});
  const run=button('В очередь',assign,'primary');
  run.id='assignment-run';
  const assignment=panel(h(link?'Передать ответ':'Новое задание'),field('Общая цель',goal));
  if(link)assignment.append(field('Публичный фрагмент ответа для первого специалиста',draft),
    muted('Удалите личные данные и посторонние инструкции. Оставьте поле пустым, чтобы отправить только цель.'));
  assignment.append(review,el('label',{className:'check'},consent,statement),row(run));
  root.append(library,ready?assignment:panel(h('Подключите локальную модель'),
    muted('Для фоновых заданий разрешите передачу публичных сообщений.'),row(button('Настроить модель',()=>go('models')))));
  view.append(root);

  function reset(){consent.checked=false;run.disabled=true}
  root.oninput=e=>{if(e.target!==consent)reset()};
  consent.onchange=()=>run.disabled=!consent.checked;
  function valid(control,max){
    const size=new TextEncoder().encode(control.value).length;
    if(control.value.trim()&&size<=max)return true;
    control.focus();toast(control.value.trim()?`Сократите текст: ${size} из ${max} байт UTF-8.`:'Заполните поле.');
    return false;
  }
  async function submit(op,data,done){
    reset();root.disabled=true;
    try{
      const result=await api(op,data);
      if(view.isConnected)done(result);
    }catch(e){if(view.isConnected)toast(explain(e))}
    finally{root.disabled=false}
  }
  function edit(profile){
    reset();consent.disabled=true;
    for(const button of review.querySelectorAll('button'))button.disabled=true;
    const role=input('profile-role','text',profile?.role),instructions=el('textarea',{
      id:'profile-instructions',rows:4,value:profile?.instructions||'',placeholder:'Как работать с целью и в каком виде вернуть ответ'});
    const tier=select('profile-tier',Object.fromEntries(['t1','t2','t3'].map(t=>[t,ready?`${t.toUpperCase()} · ${config.models[t]}`:t.toUpperCase()])));
    tier.value=profile?.tier||'t2';
    const limit=input('profile-limit','number',profile?.max_output??config.max_output??512);
    const capacity=input('profile-capacity','number',profile?.capacity??4),steps=input('profile-steps','number',profile?.steps??4);
    limit.min=capacity.min=steps.min=1;limit.max=32768;capacity.max=16;steps.max=8;
    const memory=el('input',{type:'checkbox',checked:!!profile?.host,autocomplete:'off'});
    const host=input('profile-host','text',profile?.host||'web');
    const extra=stack(div('two',field('Хост памяти',host),field('Шагов · 1–8',steps)),
      muted('Каждый вызов и передачу результата модели нужно подтвердить в очереди.'));
    extra.hidden=!memory.checked;
    memory.onchange=()=>{
      extra.hidden=!memory.checked;
      if(extra.hidden)steps.value=profile?.steps??4;
    };
    const ref=profile?{id:profile.id,revision:profile.revision}:{};
    function save(){
      if(!valid(role,80)||!valid(instructions,2048)||!limit.reportValidity()||!capacity.reportValidity())return;
      if(memory.checked&&(!host.reportValidity()||!steps.reportValidity()))return;
      submit('jobs.profile.save',{...ref,role:role.value,instructions:instructions.value,tier:tier.value,
        max_output:limit.valueAsNumber,capacity:capacity.valueAsNumber,steps:steps.valueAsNumber,host:memory.checked?host.value:''},saved=>{
        if(profile)Object.assign(profile,saved);else profiles.push(saved);
        show();
      });
    }
    function remove(){
      if(!confirm(`Удалить профиль «${profile.role}»?`))return;
      submit('jobs.profile.delete',ref,()=>{
        profiles.splice(profiles.indexOf(profile),1);
        if(route.includes(profile))route.splice(route.indexOf(profile),1);
        show();
      });
    }
    const saveButton=button('Сохранить',save,'primary');saveButton.id='profile-save';
    library.replaceChildren(h(profile?'Изменить профиль':'Новый профиль'),field('Роль',role),field('Инструкции',instructions),
      field('Модель',tier),div('two',field('Токенов на ответ',limit),field('Мест в очереди',capacity)),
      muted('От 1 до 16 заданий, включая ожидающие подтверждения.'),
      el('label',{className:'check'},memory,'Поиск в публичной памяти'),extra,
      row(saveButton,profiles.length?button('Отмена',show):null,profile?button('Удалить',remove,'danger'):null));
    role.focus();
  }
  function show(){
    reset();
    const create=button('Новый профиль',()=>edit());create.id='profile-new';create.disabled=profiles.length>=16;
    library.replaceChildren(div('row spread',h('Профили'),create));
    if(!profiles.length){
      assignment.hidden=true;return edit();
    }
    assignment.hidden=false;
    for(const p of profiles){
      const add=button(p.role,()=>{route.push(p);show()},'specialist-add');
      add.ariaLabel='Добавить: '+p.role;
      add.disabled=!ready||route.includes(p)||route.length>=6||p.active>=p.capacity;
      const change=button('Изменить',()=>edit(p),'ghost');
      change.ariaLabel='Изменить: '+p.role;change.disabled=p.active>0;
      library.append(div('specialist-profile stack',div('row spread',add,change),
        muted(`${p.tier.toUpperCase()} · ${p.host?'Память: '+p.host:'Без инструментов'} · Занято ${p.active} из ${p.capacity}`),
        p.active?muted('Изменение и удаление доступны после завершения заданий.'):null));
    }
    if(!ready)return;
    review.replaceChildren();
    consent.disabled=!route.length;
    if(!route.length)review.append(muted('Нажмите на роль, чтобы назначить специалиста. Для цепочки выберите от 2 до 6 разных ролей по порядку.'));
    for(const [index,p] of route.entries()){
      const remove=button('Убрать',()=>{route.splice(index,1);show()},'ghost');
      remove.ariaLabel='Убрать: '+p.role;
      const tools=p.host?`Память: ${p.host} · до ${p.steps} шагов. Каждый вызов и отправка результата — с подтверждением.`:'Без инструментов';
      review.append(div('specialist-step stack',div('row spread',el('h3',{},`${index+1}. ${p.role}`),remove),
        muted(`${p.tier.toUpperCase()} · ${config.models[p.tier]} · ${config.base_url}`),
        div('agent-text',p.instructions),muted(`До ${p.max_output} токенов на ответ · ${tools}`)));
      if(p.max_output>config.max_output){
        consent.disabled=true;
        review.append(div('failure',`Снизьте лимит ответа в профиле до ${config.max_output} токенов.`));
      }
    }
    if(route.length>1)review.append(div('notice','Каждый получит общую цель и свои инструкции. Следующему автоматически передаётся только итоговый ответ предыдущего, без журнала шагов и исходных результатов инструментов.'));
    statement.textContent='Данные публичны. Разрешаю отправку указанным моделям, '+
      (route.length>1?'автоматическую передачу ответов по цепочке, ':'')+
      'сохранение заданий и результатов на сервере и работу после выхода из панели.';
  }
  function assign(){
    if(!consent.checked||consent.disabled||!valid(goal,4096))return;
    if(draft?.value&&!valid(draft,8192))return;
    const source=draft?.value?{id:link.id,revision:link.revision,text:draft.value}:null;
    submit('jobs.assign',{class:'public',background:true,goal:goal.value,source,
      route:route.map(({id,revision,tier})=>({id,revision,destination:{kind:'local',base_url:config.base_url,model:config.models[tier]}}))},
      rows=>go('jobs',rows[0].id));
  }
  show();
}
