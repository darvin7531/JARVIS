export async function sessions({api,el,row,div,button,field,input,h,muted,toast,go,explain,config,sidebar},draft,tier,requested){
  const items=await sidebar.load();
  const id=requested===undefined?items[0]?.id:requested.id;
  const item=items.find(chat=>chat.id===id);
  const operation=item?.watch||item?.count<=32?'session.open':'session.page';
  let current=id?await api(operation,{id}):{id:null,revision:0,turns:[]};
  const key=()=>({id:current.id,revision:current.revision});
  const open=id=>go('chat',{id});
  const error=explain;
  const bar=el('fieldset',{className:'session-bar stack',ariaLabel:'Управление чатом'});
  const context=el('fieldset',{className:'session-options stack',ariaLabel:'Контекст сообщения'});
  const action=(id,label,fn,cls='')=>Object.assign(button(label,fn,cls),{id:'session-'+id});
  const checkbox=id=>el('input',{id:'session-'+id,type:'checkbox',autocomplete:'off'});

  function render(thread,display){
    thread.replaceChildren();
    function show(page,target){
      let seq=(page.before||1)-1;
      for(const turn of page.turns){
        display(turn,target,seq+1);
        if(++seq!==requested?.seq)continue;
        const answer=target.lastElementChild;
        answer.tabIndex=-1;
        requestAnimationFrame(()=>{
          if(!answer.isConnected)return;
          answer.focus();answer.scrollIntoView({block:'center'});
        });
      }
    }
    if(current.previous)thread.append(action('previous','← Предыдущая часть',()=>open(current.previous),'ghost'));
    show(current,thread);
    if(current.next)thread.append(action('next','Следующая часть →',()=>open(current.next),'ghost'));
    let before=current.before;
    if(!before)return;
    const older=action('older','Показать более ранние сообщения',async()=>{
      if(older.disabled)return;
      older.disabled=true;
      const snapshot=current;
      try{
        const page=await api('session.page',{...key(),before});
        if(!older.isConnected||snapshot!==current)return;
        if(page.id!==current.id||page.revision!==current.revision)throw Error('session_stale');
        const fragment=document.createDocumentFragment();
        show(page,fragment);
        const anchor=older.nextElementSibling,top=anchor.getBoundingClientRect().top;
        older.after(fragment);
        before=page.before;
        if(!before)older.remove();
        window.scrollBy(0,anchor.getBoundingClientRect().top-top);
      }catch(e){if(older.isConnected&&snapshot===current)toast(error(e))}
      finally{older.disabled=false}
    },'ghost');
    if(current.previous)thread.firstElementChild.after(older);else thread.prepend(older);
    if(requested?.seq<before)toast('Нажмите «Показать более ранние сообщения», чтобы найти ответ.');
  }

  function dialog(title,...children){
    const close=button('Закрыть',()=>box.close(),'ghost');
    const box=el('dialog',{className:'session-dialog panel',ariaLabel:title},
      div('stack',div('row spread',h(title),close),...children));
    box.onclose=()=>box.remove();
    sidebar.dialog.close();
    document.getElementById('content').append(box);box.showModal();return box;
  }
  function rename(){
    const name=input('session-title','text',current.title),message=el('div',{className:'failure',role:'alert'});
    name.maxLength=96;name.autofocus=true;
    const save=el('button',{id:'session-save',className:'primary'},'Сохранить');
    const form=el('form',{className:'stack'},field('Название чата',name),message,row(save));
    const box=dialog('Переименовать чат',form);
    box.oncancel=e=>{if(bar.disabled)e.preventDefault()};
    name.select();
    form.onsubmit=async e=>{
      e.preventDefault();
      const title=name.value.trim();
      if(!title){message.textContent='Введите название.';name.focus();return}
      bar.disabled=true;
      try{
        current=await api('session.rename',{...key(),title});
        update();sidebar.load();box.close();
      }catch(e){message.textContent=error(e)}finally{bar.disabled=false}
    };
  }
  async function clear(){
    if(!current.id)return open(null);
    if(!confirm(`Удалить чат «${current.title}» со всеми сообщениями с сервера? Восстановить его не получится.`))return;
    sidebar.dialog.close();
    const chat=document.getElementById('content');
    chat.inert=true;
    try{
      await api('session.delete',key());
      if(bar.isConnected)open(null);
    }catch(e){toast(error(e))}finally{chat.inert=false}
  }
  function memory(){
    const host=input('session-host','text','web'),query=input('session-query','search');
    host.maxLength=128;query.maxLength=256;query.autofocus=true;
    const find=el('button',{id:'session-find'},'Найти');
    const form=el('form',{className:'row'},field('Хост памяти',host),field('Поиск по заметкам',query),find);
    const results=el('div',{className:'session-results stack',ariaLive:'polite'});
    const box=dialog('Публичные заметки',form,muted('Выберите заметку, чтобы добавить её текст в черновик.'),results);
    form.oninput=()=>results.replaceChildren();
    form.onsubmit=async e=>{
      e.preventDefault();
      const data={host:host.value.trim(),query:query.value.trim()};
      if(!data.host||!data.query){results.replaceChildren(muted('Укажите хост и фразу для поиска.'));return}
      find.disabled=true;
      try{
        const notes=await api('ctl.notes',data);
        if(host.value.trim()!==data.host||query.value.trim()!==data.query)return;
        results.replaceChildren();
        for(const note of notes){
          if(note.classification!=='public'||note.stale)continue;
          results.append(button(note.text,()=>{
            draft.value+=(draft.value?'\n':'')+note.text;
            draft.dispatchEvent(new Event('input',{bubbles:true}));
            box.close();draft.focus();
          },'session-note'));
        }
        if(!results.childElementCount)results.append(muted('Публичных заметок не найдено.'));
      }catch(e){results.replaceChildren(div('failure',error(e)))}finally{find.disabled=false}
    };
  }

  const temporary=checkbox('temporary');
  const choice=el('label',{className:'check'},temporary,'Временный чат без сохранения');
  const edit=action('rename','Переименовать',rename,'ghost');
  const remove=action('delete','Очистить чат',clear,'ghost');
  const actions=row(edit,remove);
  bar.append(choice,actions);

  const local=draft&&config.kind==='local',replay=checkbox('context'),destination=el('span');
  const consent=el('label',{className:'check'},replay,destination);
  const report=el('small',{role:'status'});
  let model;
  function modelChanged(){
    replay.checked=false;report.textContent='';
    model=config.models[tier.value];
    destination.replaceChildren('Передавать историю локальной модели',el('br',{}),el('small',{},`${model} · ${config.base_url}`));
  }
  if(draft){
    if(local){modelChanged();tier.addEventListener('change',modelChanged)}
    context.append(div('row spread',local?consent:muted('Сводки T2 — по отдельному согласию.'),
      action('memory','Вставить заметку',memory)),report);
  }
  function update(){
    sidebar.current(current);
    if(temporary.checked)document.getElementById('title').textContent='Временный чат';
    choice.hidden=!draft||!!current.id;
    edit.hidden=!current.id;
    remove.textContent=current.id?'Удалить чат':'Очистить чат';
    remove.classList.toggle('danger',!!current.id);
    consent.hidden=temporary.checked;
    if(temporary.checked)replay.checked=false;
  }
  temporary.onchange=update;update();
  function request(){
    if(temporary.checked){temporary.disabled=true;return null}
    if(local&&model!==config.models[tier.value])modelChanged();
    return {...key(),context:!!local&&replay.checked};
  }
  function commit(meta){
    current=meta;
    if(!bar.isConnected)return;
    update();sidebar.load();
    if(local)report.textContent=replay.checked&&meta.used!=null?
      `Последний запрос · пар из истории: ${meta.used}${meta.compacted?' · контекст сокращён':''}`:'';
  }
  function busy(value){bar.disabled=context.disabled=value}
  return {bar,render,turns:current.turns,watch:current.watch,count:()=>current.count,context,temporary,request,commit,busy,key};
}
