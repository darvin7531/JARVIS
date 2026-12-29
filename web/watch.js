import {jobTime} from './agent.js';

const intervals={15:'Каждые 15 минут',60:'Каждый час',360:'Каждые 6 часов',1440:'Раз в сутки'};
const errors={
  invalid_request:'Проверьте тему, адрес и фразы. Используйте только печатные символы.',
  invalid_source:'Нужен публичный HTTPS-адрес без логина, пароля, параметров и #.',
  stale_review:'Наблюдение изменилось. Сверьте данные перед повтором.',
  watch_limit:'Достигнут лимит наблюдений. Удалите ненужное, чтобы добавить новое.',
  watch_paused:'Проверки на паузе. Проверьте разделы «Автоматизация» и «Автономность».',
  interrupted:'Проверка прервалась. Следующая пройдёт по расписанию.',
  remote_failed:'Источник не ответил. Проверьте адрес и доступность сайта.'
};

export function renderWatch(view,{el,div,button,api,explain}){
  const error=code=>errors[code]||explain(Error(code));
  const field=(title,input)=>el('label',{},title,input);
  const input=(id,props={})=>el('input',{id:'watch-'+id,autocomplete:'off',...props});
  const select=(id,values)=>el('select',{id:'watch-'+id},
    ...Object.entries(values).map(([value,label])=>el('option',{value},label)));
  const topic=input('topic',{placeholder:'Например, релизы Atlas'});
  const source=select('source',{page:'Страница',search:'Поиск SearXNG'});
  const minutes=select('minutes',intervals);
  const url=input('url',{type:'url',spellcheck:false,dir:'ltr'}),address=el('span');
  const query=input('query'),searchField=field('Публичный запрос для SearXNG',query);
  const terms=el('textarea',{id:'watch-terms',rows:2,autocomplete:'off',placeholder:'Оставьте пустым для всех изменений'});
  const consent=input('consent',{type:'checkbox'}),preview=el('span');
  const save=button('Начать наблюдение',()=>change('add',proposal),'primary');
  const issue=el('span',{className:'warn',role:'status'});
  const form=el('fieldset',{className:'watch-form stack'},
    div('watch-fields',field('Тема',topic),field('Источник',source),field('Частота',minutes)),
    field(address,url),searchField,
    field('Любая из фраз · до 8, по одной в строке',terms),
    el('label',{className:'check watch-consent'},consent,preview),
    div('row spread',issue,save));
  const editor=el('details',{},el('summary',{},'Новое наблюдение'),form);
  const notice=div('warn','Чтобы начать или возобновить наблюдение, смените режим «Всегда спрашивать» в разделе «Автономность». Подойдёт «Обычный».');
  notice.hidden=true;
  const list=el('fieldset',{className:'watch-list stack',hidden:true});
  const status=el('div',{role:'alert',className:'failure'});
  view.append(div('muted','Первую проверку JARVIS проведёт без уведомления. Об изменениях напишет в новый чат «Наблюдение».'),
    notice,editor,status,list,
    div('muted rule','При изменении настроек автономности все наблюдения встанут на паузу.'));

  let review=true,busy=false,timer,version=0,previous,command,proposal;
  function values(){
    return {topic:topic.value.trim(),url:url.value.trim(),query:source.value==='search'?query.value.trim():'',
      terms:terms.value.split('\n').map(s=>s.trim()).filter(Boolean),minutes:Number(minutes.value),
      background:true,class:'public'};
  }
  function update(){
    const data=values(),search=source.value==='search';
    address.textContent=search?'HTTPS-адрес SearXNG с путём /search':'Публичная HTTPS-страница без параметров и #';
    url.placeholder=search?'https://search.example/search':'https://example.org/releases';
    searchField.hidden=!search;
    const problem=[...data.topic].length>96?'Сократите тему до 96 символов.':
      data.url&&(!url.validity.valid||!/^https:\/\/[^/@]+(?:\/|$)/i.test(data.url)||/[?#\\\s\p{C}]/u.test(data.url))?errors.invalid_source:
      search&&data.url&&!data.url.endsWith('/search')?'Адрес SearXNG должен заканчиваться на /search.':
      [...data.query].length>256?'Сократите запрос до 256 символов.':
      data.terms.length>8||data.terms.some(s=>[...s].length>64)?'Укажите до 8 фраз по 64 символа или меньше.':
      /\p{C}/u.test(data.topic+data.query+data.terms.join(''))?'Используйте только печатные символы.':'';
    issue.textContent=problem;
    consent.disabled=review||!!problem||!data.topic||!data.url||(search&&!data.query);
    consent.checked=false;save.disabled=true;
    proposal=data;
    const action=search?'отправлять публичный запрос':'проверять публичную страницу';
    preview.replaceChildren(`Разрешаю ${intervals[data.minutes].toLowerCase()} ${action} даже после выхода.`,
      el('bdi',{dir:'ltr'},data.url));
    if(search)preview.append(el('bdi',{},'Запрос: '+data.query));
    preview.append('Одна проверка — один вызов инструмента. Облачная модель не вызывается и не получает данные.');
  }
  form.oninput=({target})=>{
    if(target===consent)save.disabled=!consent.checked;
    else update();
  };
  function reset(text){
    const link=text.match(/https?:\/\/\S+/i)?.[0]||'';
    topic.value=text.replace(link,'').replace(/\s+/g,' ').trim();url.value=link;
    source.value='page';minutes.value='360';query.value=terms.value='';
    command=text;
  }
  function item(row){
    const {enabled,running,checked,next}=row;
    const action=(title,op,style)=>button(title,()=>change(op,row),style);
    const toggle=enabled?action('Приостановить','pause'):action('Возобновить','resume');
    toggle.disabled=!enabled&&review;
    const check=action('Проверить сейчас','check');
    check.disabled=running;
    return div('watch-item stack rule',
      div('row spread',el('strong',{dir:'auto'},row.topic),
        div(enabled?'pill':'pill off',!enabled?'На паузе':running?'Проверяю…':intervals[row.minutes])),
      div('watch-target',el('bdi',{dir:'ltr'},row.url),row.query?el('bdi',{},'Запрос: '+row.query):null,
        row.terms.length?div('muted','Любая из фраз: '+row.terms.join(' · ')):null),
      div('muted',checked?'Последняя проверка: '+jobTime(checked):'Проверок пока не было',
        enabled&&next?' · Следующая: '+jobTime(next):''),
      row.error?div('failure',error(row.error)):null,
      div('row watch-actions',toggle,enabled?check:null,action('Удалить','delete','danger')));
  }
  async function load(policy=false){
    clearTimeout(timer);
    const n=++version;
    try{
      if(policy){
        const state=await api('autonomy.get');
        if(n!==version)return;
        review=state.mode==='review';
        notice.hidden=!review;
        update();
      }
      const rows=await api('watch.list');
      if(n!==version)return;
      const state=JSON.stringify([review,rows]);
      if(previous!==state){
        previous=state;list.replaceChildren(...rows.map(item));list.hidden=!rows.length;
        if(!rows.length)editor.open=true;
      }
      if(rows.some(row=>row.enabled))timer=setTimeout(()=>{
        if(view.closest('dialog[open]'))load();
      },4000);
    }catch(e){
      if(n===version)status.replaceChildren(error(e.message),' ',button('Повторить',()=>{status.replaceChildren();load(true)}));
    }
  }
  async function change(op,row){
    if(busy)return;
    if(op==='delete'&&!confirm(`Удалить наблюдение «${row.topic}»?`))return;
    if(op==='resume'&&!confirm(`Возобновить проверки, в том числе после выхода?\n${intervals[row.minutes]} · 1 вызов инструмента Core за проверку. Модель не участвует и не получает данные.\n${row.url}${row.query?'\nПубличный запрос: '+row.query:''}`))return;
    version++;clearTimeout(timer);
    form.disabled=list.disabled=busy=true;status.replaceChildren();
    try{
      await api('watch.'+op,op==='add'?row:{id:row.id,revision:row.revision});
      if(op==='add'){
        reset('');editor.open=false;update();
      }
    }catch(e){status.textContent=error(e.message)}
    finally{
      await load(!!status.textContent);
      form.disabled=list.disabled=busy=false;
    }
  }
  return text=>{
    if(command===undefined||text!==undefined&&text!==command)reset(text||'');
    if(text!==undefined||topic.value||url.value)editor.open=true;
    status.replaceChildren();
    if(!busy){review=true;list.hidden=true;notice.hidden=true;previous=undefined}
    update();
    if(!busy)load(true);
  };
}
