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
    box.onclose=()=>box.remove();
    sidebar.dialog.close();view.append(box);box.showModal();
    try{render(await api('session.prepare',key))}
    catch(e){status.textContent='';error.textContent=explain(e)}

    function render(state){
      if(!box.open||!box.isConnected)return;
      const {summary,target,enabled}=state;
      status.textContent=`${statuses[state.status]} · До реплики: ${state.through} · Подходящих реплик: ${state.eligible} · Токенов: ${state.tokens}`;
      if(state.input_tokens!=null)status.textContent+=` · Вход последнего измеренного запроса: ${state.input_tokens}`;
      const preview=el('pre',{className:'review',tabIndex:0,ariaLabel:'Текст сводки'});
      preview.textContent=summary||'Сводки пока нет.';
      const draft=view.querySelector('#draft');
      const insert=button('Вставить в черновик',()=>{
        const details=draft.closest('details');
        if(details)details.open=true;
        draft.value+=(draft.value?'\n\n':'')+summary;
        draft.dispatchEvent(new Event('input',{bubbles:true}));
        box.close();draft.focus();
      });
      insert.disabled=!summary||!draft||!!draft.closest('[hidden]');
      const consent=el('input',{type:'checkbox',autocomplete:'off',disabled:!target});
      const save=button(enabled?'Отозвать согласие':'Включить сводки T2',async()=>{
        if(!enabled&&(!target||!consent.checked))return;
        save.disabled=consent.disabled=true;
        error.textContent='';
        try{
          render(await api('session.prepare.save',{...key,version:state.revision,enabled:!enabled,target:enabled?null:target}));
          if(box.open)status.focus();
        }catch(e){
          if(!box.open)return ui.toast(explain(e));
          error.textContent=explain(e);
          consent.checked=consent.disabled=false;save.disabled=!enabled;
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
