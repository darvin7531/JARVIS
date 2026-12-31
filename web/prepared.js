const statuses={
  off:'Сводки T2 отключены',local:'Локальная сводка',waiting:'Ждём новых реплик',
  running:'T2 готовит сводку',ready:'Сводка T2 готова',failed:'Не удалось обновить сводку',
  stale:'Назначение устарело'
};

export function prepared(ui,saved,view){
  if(saved.watch)return;
  const {el,button,div,stack,h,muted,sidebar,api,explain}=ui;
  const title='Сводка чата';
  const open=button(title,show);
  open.ariaHasPopup='dialog';
  open.hidden=!saved.key().id;
  saved.bar.append(open);
  if(open.hidden){
    // The first saved turn updates the session bar without reopening the chat.
    const observer=new MutationObserver(()=>{
      if(!saved.key().id)return;
      open.hidden=false;observer.disconnect();
    });
    observer.observe(saved.bar,{attributes:true,subtree:true,attributeFilter:['hidden']});
  }

  async function show(){
    const key=saved.key();
    const close=button('Закрыть',()=>box.close(),'ghost');
    const status=el('div',{role:'status',tabIndex:-1},'Загружаем сводку…');
    const error=el('div',{role:'alert',className:'failure'});
    const content=stack();
    const box=el('dialog',{className:'session-dialog panel',ariaLabel:title},
      stack(div('row spread',h(title),close),status,error,content));
    let timer,refresh,request=0;
    const active=()=>box.open&&box.isConnected;
    const resume=()=>{if(!document.hidden)refresh?.()};
    window.addEventListener('focus',resume);
    document.addEventListener('visibilitychange',resume);
    box.onclose=()=>{
      clearTimeout(timer);
      window.removeEventListener('focus',resume);
      document.removeEventListener('visibilitychange',resume);
      box.remove();
    };
    sidebar.dialog.close();view.append(box);box.showModal();
    try{render(await api('session.prepare',key))}
    catch(e){status.textContent='';error.textContent=explain(e)}

    function render(state,failure){
      if(!active())return;
      const {target,enabled}=state;
      const usable=enabled?state.status==='ready':state.status==='local';
      const summary=usable&&!failure?state.summary:'';
      error.textContent=failure?explain(failure):'';
      status.textContent=`${statuses[state.status]} · До реплики: ${state.through} · Подходящих реплик: ${state.eligible} · Токенов: ${state.tokens}`;
      if(state.input_tokens!=null)status.textContent+=` · Вход последнего измеренного запроса: ${state.input_tokens}`;
      if(failure)status.textContent='Не удалось проверить сводку.';
      const preview=el('pre',{className:'review',tabIndex:0,ariaLabel:'Текст сводки'});
      preview.textContent=summary||'Сводки пока нет.';
      const draft=view.querySelector('#draft');
      const insert=button('Вставить в черновик',()=>refresh(true));
      const available=()=>summary&&draft?.isConnected&&!draft.closest('[hidden]');
      insert.disabled=!available();
      function poll(){
        if(enabled&&['running','waiting','ready'].includes(state.status))timer=setTimeout(resume,2000);
      }
      refresh=async(inserting=false)=>{
        if(!active())return;
        clearTimeout(timer);
        const serial=++request;
        if(inserting)insert.disabled=true;
        try{
          const next=await api('session.prepare',{...key,refresh:true});
          if(!active()||serial!==request)return;
          const current=saved.key();
          if(current.id!==key.id||current.revision!==key.revision)throw Error('session_stale');
          // A SQLite refresh cannot clear a provider mismatch detected on open.
          if(state.status==='stale'&&next.enabled&&next.revision===state.revision)next.status='stale';
          const changed=['revision','enabled','status','summary','through','eligible','tokens','input_tokens']
            .some(field=>next[field]!==state[field]);
          if(changed||failure){
            render({...next,target});
            if(inserting)error.textContent='Сводка изменилась. Проверьте текст перед вставкой.';
            return;
          }
        }catch(e){
          if(serial===request)render(state,e);
          return;
        }
        insert.disabled=!available();
        if(!inserting||insert.disabled)return poll();
        const details=draft.closest('details');
        if(details)details.open=true;
        draft.value+=(draft.value?'\n\n':'')+summary;
        draft.dispatchEvent(new Event('input',{bubbles:true}));
        box.close();draft.focus();
      };
      if(!failure)poll();
      const consent=el('input',{type:'checkbox',autocomplete:'off',disabled:!target||!!failure});
      const save=button(enabled?'Отозвать согласие':'Включить сводки T2',async()=>{
        if(!enabled&&(!target||!consent.checked))return;
        clearTimeout(timer);refresh=null;request++;
        insert.disabled=save.disabled=consent.disabled=true;
        error.textContent='';
        try{
          render(await api('session.prepare.save',{...key,version:state.revision,enabled:!enabled,target:enabled?null:target}));
          if(active())status.focus();
        }catch(e){
          if(!active())return ui.toast(explain(e));
          render(state,e);
        }
      },enabled?'danger':'primary');
      save.disabled=!enabled;
      consent.onchange=()=>{save.disabled=!consent.checked};
      content.replaceChildren(
        muted('Для длинных чатов локальная сводка доступна без модели. При обычной отправке сводка не добавляется.'),
        preview,div('warn',ui.config?.direct_send?
          'Включена прямая отправка. Проверьте черновик: по нажатию Enter весь текст уйдёт в облако без подтверждения.':
          'Проверьте текст перед отправкой. При прямой отправке весь черновик уйдёт в облако без подтверждения.'),insert,
        h(`Фоновые сводки T2 · ${enabled?'согласие дано':'отключены'}`),
        muted(target?`${target.kind} · ${target.model} · ${target.base_url}`:'Назначение T2 недоступно.'),
        muted('После включения JARVIS автоматически отправляет в T2 новые публичные сообщения этого чата на T2, ответы и предыдущую сводку T2. Старые сообщения, ходы с вызовами инструментов, прикреплёнными цитатами и сообщения из Telegram не включаются. Запросы могут оплачиваться и после выхода.'),
        enabled?muted('Согласие можно отозвать без доступа к провайдеру. Чтобы возобновить после ошибки или смены модели, отключите сводки и включите их заново. Уже отправленный запрос отменить нельзя.'):el('label',{className:'check'},consent,'Разрешаю автоматически передавать эти данные в T2 для сводок в фоне.'),
        save);
    }
  }
}
