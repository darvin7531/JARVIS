// Render the actual catalog before asking the owner to share its schemas.
import {agentError,renderAgent} from './agent.js';

export function cloudTools(ui,enabled,consent){
  const {api,el,stack,muted,div,explain}=ui;
  const root=stack();
  let selected,version=0;
  async function load(){
    const current=++version;
    consent.checked=false;selected=null;root.replaceChildren();
    if(!enabled.checked)return;
    const choices=stack(),preview=stack();
    const items=[{builtin:'memory',host:'web'},{builtin:'tasks'}];
    root.append(muted('Память web и список задач Core · до 4 вызовов. Каждый вызов и передачу результата вы подтверждаете отдельно.'),choices,preview);
    function option(item,label){
      const box=el('input',{type:'checkbox',autocomplete:'off'});
      choices.append(el('label',{className:'check'},box,label));
      box.onchange=()=>{
        if(box.checked)items.push(item);else items.splice(items.indexOf(item),1);
        review();
      };
    }
    async function review(){
      const rev=++version;
      selected=null;consent.checked=false;
      preview.replaceChildren(muted('Проверяю список…'));
      if(items.length>32)return preview.replaceChildren(div('failure','Оставьте до 32 инструментов.'));
      try{
        const schemas=await api('ext.catalog',{items});
        if(rev!==version)return;
        selected=[...items];consent.checked=false;
        preview.replaceChildren(el('details',{id:'cloud-schemas'},
          el('summary',{},'Схемы для модели: '+schemas.map(s=>s.name).join(', ')),
          el('pre',{className:'review'},JSON.stringify(schemas,null,2))));
      }catch(e){if(rev===version)preview.replaceChildren(div('failure',explain(e)))}
    }
    try{
      const {project,servers}=await api('ext.list');
      if(version!==current)return;
      for(const entry of project)option(entry.item,entry.label);
      for(const server of servers.filter(s=>s.enabled))for(const tool of server.tools){
        option({name:server.name,revision:server.revision,tool:tool.name},`${server.name} / ${tool.name}`);
      }
      if(choices.childElementCount)choices.prepend(muted('Добавить к сообщению:'));
      await review();
    }catch(e){if(version===current)preview.replaceChildren(div('failure',explain(e)))}
  }
  return {root,load,selection:()=>selected};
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
