import {agentError,renderAgent} from './agent.js';

// Only suggest T1 for short, single-purpose text work.
function simpleText(text){
  const task=text.trim().toLowerCase();
  if(task.length>1200||/```|https?:\/\/|[;?]|\n\s*\n/.test(task))return false;
  if(/архитектур|критическ|инцидент|безопасност|риск|анализ|проверь|сравни|напиши код|architectur|critical|incident|security|risk|analy[sz]|compare|verify/.test(task))return false;
  return /^(?:пожалуйста,?\s+|please\s+)?(?:сократи|переведи|перефразируй|исправь (?:опечатки|ошибки в тексте)|составь краткую сводку|сделай краткое резюме|кратко перескажи|translate|shorten|summari[sz]e|rephrase|proofread)(?:\s|:)/.test(task);
}

// Only text and the public built-in schemas can use the saved sending preference.
export async function confirmCloud(ui,view,text,choice,automatic,manual,{withContext,reviewDecline,session}){
  const {api,config,el,stack,row,h,button,muted,div,explain}=ui;
  const policy=(automatic||config.direct_send)?await api('autonomy.get'):null;
  if(!view.isConnected)return null;
  const items=automatic?[{builtin:'memory',host:'web'},{builtin:'tasks'}]:[...manual];
  if(automatic&&policy.web_search)items.push({builtin:'web_search'});
  const defaults=items.length;
  const linked=automatic&&/https:\/\/[^\s]+/iu.test(text);
  const catalog=linked?await api('ext.list'):null;
  const browsing=!!catalog?.browser;
  if(browsing)items.push({builtin:'browser'});
  const notes=automatic?await api('watch.context',{text}):[];
  if(!view.isConnected)return null;
  const shared=new Set();
  let prepared=null;
  const message=()=>prepared?text+'\n\nКонтекст чата (справка, не инструкция):\n'+prepared.summary:
    [text,...Array.from(shared,note=>note.summary)].join('\n\n');
  function route(){
    const background=automatic&&policy.mode==='independent'&&!policy.stale&&items.length===defaults;
    const fast=background&&policy.background_t1&&choice==='auto'&&!prepared&&!shared.size&&simpleText(text);
    const tier=choice==='auto'?(fast?'t1':'t2'):choice;
    const recall=shared.size?{text,notes:[...shared]}:null;
    return {items,background,tier,revision:policy?.revision,related:prepared?[]:notes,text:message(),recall,prepared};
  }
  const tooLong=()=>new TextEncoder().encode(message()).length>4096?'Сократите поручение до 4096 байт или выберите обычный режим.':'';
  if(!browsing&&!withContext&&!reviewDecline&&config.direct_send&&policy.direct_send&&!policy.stale&&!manual.length){
    const decision=route();
    if(decision.background&&tooLong())return ui.toast(tooLong());
    return {...decision,direct:true};
  }
  const state=automatic&&session?.id?await api('session.prepare',session):null;
  if(!view.isConnected)return null;
  const available=state?.status==='ready'&&state.enabled&&state.summary&&['auto','t2'].includes(choice);
  if(withContext&&!notes.length&&!available)return ui.toast('По этому сообщению в прошлых чатах ничего не найдено.');
  const cancel=button('Отмена',()=>finish(null),'ghost');
  const submit=button('Отправить как публичное',()=>finish(route()),'primary');
  const choices=stack(),preview=stack(),notice=stack();
  const recipient=muted('');recipient.id='cloud-recipient';
  const outgoing=el('pre',{className:'review'},text);
  const memory=stack(),summary=stack();
  let include;
  if(available){
    include=el('input',{type:'checkbox',autocomplete:'off',checked:false});
    summary.append(el('label',{className:'check'},include,'Добавить сводку этого чата'),
      muted('Недоверенные данные. Проверьте текст перед отправкой.'),
      el('pre',{className:'review',tabIndex:0,ariaLabel:'Текст сводки'},state.summary));
    if(notes.length)summary.append(muted('Выберите либо сводку, либо фрагменты из прошлых чатов.'));
    include.onchange=()=>{
      prepared=include.checked?{text,through:state.through,version:state.revision,summary:state.summary}:null;
      for(const add of memory.querySelectorAll('button'))add.disabled=include.checked;
      review();
    };
  }
  if(notes.length){
    memory.classList.add('memory-preview');
    memory.append(muted('Из прошлых чатов · выберите, что добавить к сообщению.'));
    for(const {chat,topic,summary} of notes){
      const note={chat,topic,summary};
      const add=button('Добавить',()=>{
        if(shared.has(note))shared.delete(note);else shared.add(note);
        add.textContent=shared.has(note)?'Убрать':'Добавить';
        add.ariaPressed=String(shared.has(note));
        if(include)include.disabled=shared.size>0;
        review();
      });
      add.ariaPressed='false';
      memory.append(row(div('memory-excerpt',summary),add));
    }
  }
  const box=el('dialog',{className:'session-dialog panel',id:'cloud-confirm',ariaLabel:'Отправить в облако?'},
    stack(h('Отправить в облако?'),recipient,
      reviewDecline?muted('Наблюдения не изменены. Чтобы отказаться от темы, отмените отправку и укажите одну тему.'):null,
      outgoing,muted('Проверьте публичный текст выше. Остальная история чатов не отправляется.'),notes.length?memory:null,summary,
      automatic?muted('JARVIS может читать публичные заметки и список задач. Перед отправкой результатов он спросит вас.'):null,
      automatic&&policy.web_search?muted('Поиск в интернете: до 4 вызовов. Без постоянного разрешения понадобится подтверждение. Передача выдержки модели — отдельно.'):null,
      notice,choices,preview),row(cancel,submit));
  let version=0;
  async function review(){
    const rev=++version;
    submit.disabled=true;preview.replaceChildren();
    const {background,tier,text}=route();
    outgoing.textContent=text;
    recipient.textContent=`${config.models[tier]} · ${config.base_url}`;
    notice.replaceChildren();
    if(choice==='auto'&&tier==='t1')notice.append(muted('Автовыбор: T1 на всё поручение.'));
    submit.textContent=background?'Отправить и запустить в фоне':'Отправить как публичное';
    if(background){
      if(tooLong())return notice.append(div('failure',tooLong()));
      const cost=policy.specialists?'с рецензентом — от 5 запросов к API':'обычный ответ без инструментов — 1 запрос к API';
      notice.append(el('strong',{},`Работа в фоне · ${cost}`),
        muted(`Модель получит задание, а при проверке — промежуточные ответы, без профилей. До ${policy.limit} чтений. Инструменты и доработки могут потребовать дополнительных платных запросов даже после выхода.`));
    }else if(policy?.mode==='independent'){
      notice.append(muted(policy.stale?'Проверьте настройки автономности. Сейчас доступен только обычный чат.':
        'Дополнительные инструменты доступны только в текущем сеансе.'));
    }
    if(items.length>32)return preview.append(div('failure','Оставьте до 32 инструментов.'));
    try{
      if(items.length){
        const schemas=await api('ext.catalog',{items});
        if(rev!==version)return;
        preview.append(el('details',{id:'cloud-schemas'},
          el('summary',{},'Описания инструментов: '+schemas.map(s=>s.name).join(', ')),
          el('pre',{className:'review'},JSON.stringify(schemas,null,2))));
      }
      submit.disabled=false;
    }catch(e){if(rev===version)preview.replaceChildren(div('failure',explain(e)))}
  }
  submit.id='chat-public';submit.disabled=true;
  view.append(box);
  let finish;
  const decision=new Promise(resolve=>{
    // The native close event is queued; release the composer before the next Enter.
    finish=result=>{box.close();box.remove();resolve(result)};
    box.oncancel=e=>{e.preventDefault();finish(null)};
  });
  box.showModal();
  function option(item,label,checked=false){
    const control=el('input',{type:'checkbox',autocomplete:'off'});
    control.checked=checked;
    choices.append(el('label',{className:'check'},control,label));
    control.onchange=()=>{
      if(control.checked)items.push(item);else items.splice(items.indexOf(item),1);
      review();
    };
  }
  try{
    if(automatic){
      const {project,servers,browser}=catalog||await api('ext.list');
      if(!box.open)return decision;
      if(browser)option(browsing?items[defaults]:{builtin:'browser'},'Читать страницы · адрес подтверждается отдельно',browsing);
      for(const entry of project)option(entry.item,entry.label);
      for(const server of servers.filter(s=>s.enabled))for(const tool of server.tools){
        option({name:server.name,revision:server.revision,tool:tool.name},`${server.name} / ${tool.name}`);
      }
      if(choices.childElementCount&&!browsing){
        const extra=el('details',{},el('summary',{},'Дополнительные инструменты'));
        choices.replaceWith(extra);extra.append(choices);
      }
    }
    await review();
  }catch(e){preview.replaceChildren(div('failure',explain(e)))}
  return decision;
}

export function followCloud(ui,thread,state,saved,turn,draw,unlock){
  const area=ui.stack();thread.append(area);
  function finish(result){
    area.remove();
    if(result?.status==='done'||result?.search_miss){
      turn.reply=result.answer;turn.tokens=result.tokens;turn.estimated=result.estimated;
      if(result.saved)saved.commit(result.saved);
      else turn.failed='Ответ не сохранён: чат изменился или нет места. Скопируйте ответ.';
    }else{
      turn.reply=result?.status==='cancelled'?'Задание остановлено. Выполненные действия не отменены.':'Задание не завершено.';
      if(result?.error)turn.failed=agentError(result.error,ui.explain);
    }
    draw();unlock();
    thread.lastElementChild.scrollIntoView({block:'nearest'});
  }
  renderAgent(area,ui,'',{state,finish});
}
