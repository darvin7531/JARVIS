import {labels} from './agent.js';

export async function renderExperience(view,ui,link){
  const {api,el,row,div,stack,panel,button,field,input,select,h,muted,toast,go,explain,config}=ui;
  if(!link)return go('jobs');
  const back=button('К заданию',()=>go('jobs',link.id),'ghost');
  if(!config?.configured||config.blocked||!config.allow_public||config.kind!=='local'){
    view.append(panel(h('Подключите локальную модель'),muted('Для разбора разрешите передачу публичных сообщений.'),
      row(button('Настроить модель',()=>go('models'),'primary'),back)));
    return;
  }
  const {id,revision,status,summary}=await api('jobs.evidence',link);
  const root=el('fieldset',{className:'agent stack',ariaLabel:'Разбор задания'});
  const text=el('textarea',{id:'experience-summary',rows:7,value:summary,autocomplete:'off',spellcheck:false});
  const size=muted('');
  const tier=select('experience-tier',Object.fromEntries(['t1','t2','t3'].map(t=>[t,`${t.toUpperCase()} · ${config.models[t]}`])));
  tier.value='t2';
  const limit=input('experience-output','number',Math.min(1024,config.max_output));
  limit.min=1;limit.max=config.max_output;
  const consent=input('experience-consent','checkbox'),statement=el('span');
  const send=button('Составить черновик навыка',reflect,'primary');send.id='experience-reflect';
  const open=button('Выбрать фрагмент ответа',showAnswer);open.id='experience-answer';
  const excerpt=stack(row(open));
  const form=panel(div('row spread',h(`Статус: ${labels[status]}`),back),
    muted('Удалите личные данные и секреты. Ответ и результаты инструментов не добавляются автоматически.'),
    field('Сводка для модели',text),size,status==='done'?excerpt:null,
    div('two',field('Локальная модель',tier),field('Токенов на ответ',limit)),
    el('label',{className:'check'},consent,statement),row(send));
  root.append(form);view.append(root);
  function reset(){
    const bytes=new TextEncoder().encode(text.value).length;
    size.textContent=`${bytes} из 8192 байт UTF-8`;
    size.className=bytes>8192?'failure':'muted';
    consent.checked=false;
    consent.disabled=!text.value.trim()||bytes>8192||!limit.validity.valid;
    statement.textContent=`Данные публичны. Разрешаю отправить только эту сводку и статус «${labels[status]}» модели ${config.models[tier.value]} на ${config.base_url}.`;
    send.disabled=true;
  }
  form.oninput=e=>{if(e.target!==consent)reset()};
  consent.onchange=()=>send.disabled=!consent.checked;
  reset();

  async function showAnswer(){
    reset();root.disabled=true;
    try{
      const job=await api('jobs.open',{id});
      if(job.revision!==revision)throw Error('stale_review');
      const source=el('textarea',{id:'experience-source',rows:5,value:job.answer,readOnly:true});
      const append=button('Добавить выделенное',()=>{
        const part=source.value.slice(source.selectionStart,source.selectionEnd);
        if(!part.trim()){source.focus();return toast('Выделите фрагмент ответа.')}
        text.value+=(text.value?'\n':'')+part;
        reset();excerpt.replaceChildren(row(open));text.focus();
        text.setSelectionRange(text.value.length,text.value.length);
      });
      append.id='experience-append';
      excerpt.replaceChildren(field('Выделите в ответе текст для сводки',source),
        row(append,button('Закрыть',()=>excerpt.replaceChildren(row(open)),'ghost')));
    }catch(e){if(view.isConnected)toast(explain(e))}
    finally{root.disabled=false}
  }
  async function reflect(){
    if(!consent.checked||consent.disabled||!limit.reportValidity())return;
    const destination={kind:'local',model:config.models[tier.value],base_url:config.base_url};
    reset();root.disabled=true;send.textContent='Модель готовит черновик…';
    try{
      const draft=await api('jobs.reflect',{id,revision,text:text.value,class:'public',tier:tier.value,
        max_output:limit.valueAsNumber,destination});
      if(view.isConnected)showDraft(draft);
    }catch(e){if(view.isConnected)toast(explain(e))}
    finally{root.disabled=false;send.textContent='Составить черновик навыка'}
  }
  function showDraft({body,tokens}){
    const name=input('experience-name'),description=input('experience-description');
    name.placeholder='event-announcement';
    description.maxLength=1024;description.placeholder='Когда и зачем применять навык';
    const instructions=el('textarea',{id:'experience-body',value:body,rows:10,autocomplete:'off'});
    const review=button('Перейти к проверке',()=>{
      const content=`---\nname: ${name.value}\ndescription: ${description.value.trim()}\n---\n${instructions.value}`;
      go('extensions',{skill:true,url:'',content});
    },'primary');
    review.id='experience-review';
    const heading=el('h2',{tabIndex:-1},'Черновик навыка');
    const draft=panel(div('row spread',heading,muted(`Токены: ${tokens}`)),
      field('Инструкция в Markdown · проверьте и исправьте текст модели',instructions),
      div('two',field('Имя навыка',name),field('Краткое описание',description)),
      muted('Для имени используйте до 64 строчных латинских букв и цифр. Слова можно разделять одним дефисом.'),
      div('notice','Активация потребует отдельного подтверждения. Если на этом хосте уже есть активный навык с таким именем, новая версия заменит его.'),
      row(review,back));
    draft.oninput=()=>{
      review.disabled=name.value.length>64||!/^[a-z0-9]+(-[a-z0-9]+)*$/.test(name.value)||
        !description.value.trim()||/[\x00-\x1f\x7f-\x9f]/.test(description.value)||!instructions.value.trim();
    };
    draft.oninput();root.replaceChildren(draft);
    queueMicrotask(()=>heading.focus());
  }
}
