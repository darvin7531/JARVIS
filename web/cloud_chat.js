import {agentError,renderAgent} from './agent.js';

// Only suggest T1 for short, single-purpose text work. The owner sees the actual recipient.
function simpleText(text){
  const task=text.trim().toLowerCase();
  if(task.length>1200||/```|https?:\/\/|[;?]|\n\s*\n/.test(task))return false;
  if(/архитектур|критическ|инцидент|безопасност|риск|анализ|проверь|сравни|напиши код|architectur|critical|incident|security|risk|analy[sz]|compare|verify/.test(task))return false;
  return /^(?:пожалуйста,?\s+|please\s+)?(?:сократи|переведи|перефразируй|исправь (?:опечатки|ошибки в тексте)|составь краткую сводку|сделай краткое резюме|кратко перескажи|translate|shorten|summari[sz]e|rephrase|proofread)(?:\s|:)/.test(task);
}

// Bind disclosure to this draft, destination and the catalog shown in the dialog.
export async function confirmCloud(ui,view,text,choice,automatic,manual){
  const {api,config,el,stack,row,h,button,muted,div,explain}=ui;
  const cancel=button('Отмена',()=>box.close(),'ghost');
  const submit=button('Отправить как публичное',()=>box.close('send'),'primary');
  const items=automatic?[{builtin:'memory',host:'web'},{builtin:'tasks'}]:[...manual];
  const choices=stack(),preview=stack(),notice=stack();
  let policy,background=false,tier;
  const recipient=muted('');recipient.id='cloud-recipient';
  const box=el('dialog',{className:'session-dialog panel',id:'cloud-confirm',ariaLabel:'Отправить в облако?'},
    stack(h('Отправить в облако?'),recipient,
      el('pre',{className:'review'},text),
      muted('Отправляйте только публичный текст. История чата не передаётся.'),
      automatic?muted('Поиск по публичным заметкам и списку задач — по вашим настройкам. Перед передачей результата JARVIS спросит вас.'):null,
      notice,choices,preview,row(cancel,submit)));
  let version=0;
  async function review(){
    const rev=++version;
    submit.disabled=true;preview.replaceChildren();
    background=policy?.mode==='independent'&&!policy.stale&&items.length===2;
    const fast=background&&policy.background_t1&&choice==='auto'&&simpleText(text);
    tier=choice==='auto'?(fast?'t1':'t2'):choice;
    recipient.textContent=`${config.models[tier]} · ${config.base_url}`;
    notice.replaceChildren();
    if(fast)notice.append(muted('Автоматически выбрана T1 для простой задачи. Все этапы выполнит эта модель.'));
    submit.textContent=background?'Отправить и запустить в фоне':'Отправить как публичное';
    if(background){
      if(new TextEncoder().encode(text).length>4096)return notice.append(div('failure','Сократите поручение до 4096 байт или выберите обычный режим.'));
      notice.append(el('strong',{},'Публичное поручение · работа в фоне'),
        muted(`Модель получит задачу и свои промежуточные ответы для проверки${policy.specialists?' и рецензии':''}. Это несколько платных запросов даже после выхода. До ${policy.limit} чтений. История и профили не отправляются.`));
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
  const decision=new Promise(resolve=>box.onclose=()=>{box.remove();resolve(box.returnValue==='send'?{items,background,tier,revision:policy?.revision}:null)});
  box.showModal();
  function option(item,label){
    const control=el('input',{type:'checkbox',autocomplete:'off'});
    choices.append(el('label',{className:'check'},control,label));
    control.onchange=()=>{
      if(control.checked)items.push(item);else items.splice(items.indexOf(item),1);
      review();
    };
  }
  try{
    if(automatic){
      policy=await api('autonomy.get');
      const {project,servers}=await api('ext.list');
      if(!box.open)return decision;
      for(const entry of project)option(entry.item,entry.label);
      for(const server of servers.filter(s=>s.enabled))for(const tool of server.tools){
        option({name:server.name,revision:server.revision,tool:tool.name},`${server.name} / ${tool.name}`);
      }
      if(choices.childElementCount){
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
    if(result?.status==='done'){
      turn.reply=result.answer;turn.tokens=result.tokens;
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
