export async function sessions({api,el,row,div,button,field,input,h,muted,toast,go,explain,config},draft,tier,requested){
  const list=query=>api('session.list',{query});
  const id=requested===undefined?(await list(''))[0]?.id:requested.id;
  let current=id?await api('session.open',{id}):{id:null,revision:0,turns:[]};
  const key=()=>({id:current.id,revision:current.revision});
  const open=id=>go('chat',{id});
  const error=explain;
  const bar=el('fieldset',{className:'session-bar stack',ariaLabel:'Управление чатом'});
  const context=el('fieldset',{className:'session-options stack',ariaLabel:'Контекст сообщения'});
  const action=(id,label,fn,cls='')=>Object.assign(button(label,fn,cls),{id:'session-'+id});
  const checkbox=id=>el('input',{id:'session-'+id,type:'checkbox',autocomplete:'off'});

  function dialog(title,...children){
    const close=button('Закрыть',()=>box.close(),'ghost');
    const box=el('dialog',{className:'session-dialog panel',ariaLabel:title},
      div('stack',div('row spread',h(title),close),...children));
    box.onclose=()=>box.remove();
    bar.append(box);box.showModal();return box;
  }
  function history(){
    const search=input('session-search','search');
    search.required=false;search.autofocus=true;search.maxLength=256;
    const results=el('div',{className:'session-results stack',ariaLive:'polite'});
    dialog('История чатов',field('Поиск по названию и сообщениям',search),results);
    let timer;
    async function load(){
      const query=search.value.trim();
      try{
        const items=await list(query);
        if(query!==search.value.trim())return;
        results.replaceChildren();
        if(!items.length)results.append(muted(query?'Ничего не найдено.':'Сохранённых чатов пока нет.'));
        for(const item of items){
          const date=new Date(item.updated*1000).toLocaleString('ru-RU',{dateStyle:'short',timeStyle:'short'});
          const b=button('',()=>open(item.id),'session-item');
          if(item.id===current.id)b.ariaCurrent='true';
          b.append(el('strong',{},item.title),el('small',{},date));
          if(item.excerpt)b.append(el('small',{},item.excerpt));
          results.append(b);
        }
      }catch(e){if(query===search.value.trim())results.replaceChildren(div('failure',error(e)))}
    }
    search.oninput=()=>{
      clearTimeout(timer);results.replaceChildren(muted('Поиск…'));timer=setTimeout(load,180);
    };
    load();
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
        update();bar.disabled=false;box.close();
      }catch(e){message.textContent=error(e)}finally{bar.disabled=false}
    };
  }
  async function clear(){
    if(!current.id)return open(null);
    if(!confirm(`Удалить чат «${current.title}» со всеми сообщениями с сервера? Восстановить его не получится.`))return;
    const chat=bar.parentElement;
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

  const title=h(''),storage=muted(''),temporary=checkbox('temporary');
  const choice=el('label',{className:'check'},temporary,'Временный чат без сохранения');
  const actions=row(action('history','История',history));
  const edit=action('rename','Переименовать',rename,'ghost');
  if(draft)actions.append(action('new','Новый чат',()=>open(null)));
  if(draft||id)actions.append(edit,action('delete','Очистить чат',clear,'ghost'));
  bar.append(div('row spread',div('session-name',title,storage),actions),choice);

  const local=draft&&config.kind==='local',replay=checkbox('context'),destination=el('span');
  const consent=el('label',{className:'check'},replay,destination);
  const report=el('small',{role:'status'});
  let model;
  function modelChanged(){
    replay.checked=false;report.textContent='';
    model=config.models[tier.value];
    destination.textContent=`Передавать историю этого чата локальной модели ${model} · ${config.base_url}`;
  }
  if(draft){
    if(local){modelChanged();tier.addEventListener('change',modelChanged)}
    context.append(div('row spread',local?consent:muted('История чата в облако не отправляется.'),
      action('memory','Вставить заметку',memory)),report);
  }
  function update(){
    title.textContent=current.title||'';
    storage.textContent=temporary.checked?'Модель получает каждое сообщение отдельно':'Сохраняется на сервере JARVIS';
    if(!draft)storage.textContent=current.id?'Сохранён на сервере':'Сохранённых чатов пока нет.';
    choice.hidden=!draft||!!current.id;
    edit.hidden=!current.id;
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
    current=meta;update();
    if(local)report.textContent=replay.checked&&meta.used!=null?
      `Последний запрос · пар из истории: ${meta.used}${meta.compacted?' · контекст сокращён':''}`:'';
  }
  function busy(value){bar.disabled=context.disabled=value}
  return {bar,turns:current.turns,context,request,commit,busy,key};
}
