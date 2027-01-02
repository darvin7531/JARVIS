const project={file_list:'Список файлов',file_read:'Чтение файлов',file_search:'Поиск по тексту',
  git_status:'Состояние Git',git_diff:'Изменения Git',git_log:'История Git'};

export async function renderAutonomy(view,{el,div,button,api,explain}){
  const note=text=>div('muted',text);
  view.replaceChildren(note('Загружаем настройки…'));
  try{edit(await api('autonomy.get'))}
  catch(e){view.replaceChildren(div('failure',explain(e)),button('Повторить',()=>renderAutonomy(view,{el,div,button,api,explain})))}

  function edit(state,saved=false){
    const {revision,current,stale}=state;
    const remote=!!current?.kind;
    const modes=el('div',{className:'autonomy-modes',role:'radiogroup',ariaLabel:'Режим обычного чата'});
    function choice(value,name,hint){
      const radio=el('input',{type:'radio',name:'autonomy-mode',value,checked:state.mode===value,
        autocomplete:'off',disabled:value==='independent'&&!current});
      modes.append(el('label',{className:'check'},radio,el('span',{},el('strong',{},name),el('small',{},hint))));
    }
    choice('review','Всегда спрашивать','В чате вы подтверждаете каждый вызов и план, даже в облаке.');
    choice('standard','Обычный','Прямой поиск в публичной памяти — сразу. Планы — с вашего согласия.');
    choice('independent','Самостоятельный',current?'JARVIS работает в фоне, проверяет ответ и возвращает его в чат.':
      'Сначала подключите модель и разрешите публичные сообщения в разделе «Модели».');

    const options=div('stack autonomy-options');
    const limit=el('select',{},...Array.from({length:8},(_,i)=>el('option',{value:i+1},i+1)));
    limit.value=state.limit;
    const checkbox=checked=>el('input',{type:'checkbox',checked,autocomplete:'off'});
    const check=(box,label)=>el('label',{className:'check'},box,label);
    const specialists=checkbox(state.specialists),replan=checkbox(state.replan);
    const fast=checkbox(remote&&current.models.t1!==current.models.t2&&state.background_t1);
    fast.id='background-t1';
    const reads=new Map();
    if(current){
      const {t1,t2,t3}=current.models;
      options.append(div('autonomy-target',
        div('',el('strong',{},remote?'Облачный провайдер':'Локальные модели'),el('bdi',{dir:'ltr'},current.base_url),
          el('bdi',{dir:'ltr'},`T1: ${t1} · T2: ${t2} · T3: ${t3}`)),
        el('label',{},remote?'Чтений локальных данных':'Вызовов на план без вопросов',limit)),
        note(remote?'Обычный ответ без инструментов — 1 запрос к API, с рецензентом — от 5. Инструменты и доработки могут потребовать дополнительных запросов. Денежный лимит задайте у провайдера.':'JARVIS сам ищет в публичных заметках и передаёт результаты локальной модели. Общий предел — 8 вызовов на план.'));
      if(remote&&t1!==t2)options.append(check(fast,
        `Простые фоновые поручения — на T1 (${t1}). Для коротких переводов, сводок и правок текста. Ручной выбор отменяет автоподбор.`));
      for(const name of state.available)reads.set(name,checkbox(state.reads.includes(name)));
      if(reads.size){
        options.append(el('strong',{},'Изолированный проект · только публичные данные'),
          div('three',...Array.from(reads,([name,box])=>check(box,project[name]))));
      }else if(!remote)options.append(note('Чтение файлов и Git отключено. Доступ настраивается в разделе «Проект».'));
      options.append(check(specialists,remote?'Рецензент: дополнительно проверить ответ той же моделью без инструментов.':'Привлекать специалистов без инструментов — до четырёх из всех локальных, включая новых.'),
        check(replan,'Пересмотреть план после неудачной доработки — один раз на исполнителя.'),
        note(remote?'Фоновая работа продолжится после выхода. История и локальные профили не отправляются.':'Сайты, навыки, запись и терминал требуют подтверждения. При смене модели или прав проекта проверьте настройки заново.'));
    }
    const cloud=note('JARVIS может сам прочитать публичные заметки и список задач. Перед отправкой результата в облако он спросит вас.');
    const status=el('span',{role:'status',className:'accent'},saved?'Сохранено':'');
    const save=button('Сохранить',submit,'primary');
    const form=el('fieldset',{className:'autonomy-form stack'},
      stale?div('warn','Самостоятельный режим приостановлен. Проверьте модели и разрешения, затем сохраните настройки заново.'):null,
      modes,options,cloud,
      note('Изменение режима или прав приостановит наблюдения и остановит автоматически начатые задания. Уже отправленные запросы не отозвать.'),
      div('row spread rule',status,save));
    function policy(){
      const mode=modes.querySelector(':checked').value;
      const independent=mode==='independent';
      return {revision,mode,current,limit:independent?Number(limit.value):state.limit,
        reads:independent?Array.from(reads.keys()).filter(name=>reads.get(name).checked):[],
        background_t1:independent&&fast.checked,
        specialists:independent&&specialists.checked,replan:independent&&replan.checked};
    }
    const original=JSON.stringify(policy());
    function update(){
      const data=policy();
      options.hidden=data.mode!=='independent'||!current;
      cloud.hidden=data.mode==='review';
      save.disabled=(data.mode==='independent'&&!current)||(!stale&&JSON.stringify(data)===original);
    }
    form.onchange=()=>{status.textContent='';update()};
    update();
    view.replaceChildren(form);

    async function submit(){
      form.disabled=true;status.textContent='Сохраняем…';
      try{
        edit(await api('autonomy.save',policy()),true);
      }catch(e){
        form.disabled=false;status.className='failure';
        status.textContent=explain(e)+' Откройте «Автономность» заново, чтобы проверить настройки.';
      }
    }
  }
}
