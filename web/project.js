const groups={
  'Файлы':{file_list:'Показать папку',file_read:'Прочитать файл',file_search:'Найти текст',file_create:'Создать файл',file_edit:'Заменить фрагмент'},
  'Git':{git_status:'Проверить изменения',git_diff:'Сравнить версии',git_log:'Показать историю',git_commit:'Сохранить все изменения'},
  'Терминал':{terminal_run:'Выполнить код',process_start:'Запустить в фоне',process_list:'Показать процессы',process_output:'Прочитать вывод',process_stop:'Остановить процесс'},
  'GitHub':{github_runs:'Показать сборки',github_pulls:'Открытые запросы на слияние',github_issue:'Прочитать задачу или PR'},
  'SSH':{ssh_read:'Запросить состояние узла'}
};
const names=Object.assign({},...Object.values(groups));
const labels={path:'Путь от корня проекта',text:'Содержимое файла',query:'Текст для поиска',old:'Что заменить · одно совпадение',
  new:'На что заменить',message:'Сообщение коммита',source:'Код',runtime:'Интерпретатор',id:'ID процесса',number:'Номер',capability:'Показатель'};

export async function renderProject(view,{api,el,row,div,stack,panel,button,field,input,select,h,muted,toast,go,explain,approval}){
  const policy=await api('ext.project');
  const {revision,allow,available}=policy;
  const supported=tool=>available||tool.startsWith('github_')||tool==='ssh_read';
  const enabled=allow.filter(supported);
  const header=div('row spread',h('Рабочая папка'),div('pill',available?'Исполнитель подключён':'Нет исполнителя'));
  view.append(panel(header,muted(available?'Отдельный том без сети и доступа к файлам сервера. Храните здесь только публичные данные.':'Для файлов и команд запустите сервис project в Docker Compose. GitHub и SSH настраиваются отдельно.')));
  const boxes=new Map();
  const repo=input('project-repo','text',policy.repo),node=input('project-node','text',policy.node);
  repo.placeholder='владелец/репозиторий';node.placeholder='ID узла из Core';
  repo.required=node.required=false;
  const grid=div('project-permissions');
  for(const [title,items] of Object.entries(groups)){
    const group=stack(el('h3',{},title));
    if(title==='GitHub')group.append(field('Публичный репозиторий',repo));
    if(title==='SSH')group.append(field('Зарегистрированный узел',node));
    for(const [key,name] of Object.entries(items)){
      const box=el('input',{id:'allow-'+key,type:'checkbox',checked:allow.includes(key),disabled:!supported(key)});
      boxes.set(key,box);group.append(el('label',{className:'check'},box,name));
    }
    grid.append(group);
  }
  async function save(){
    const list=Array.from(boxes).filter(([,box])=>box.checked).map(([name])=>name);
    if(list.some(x=>x.startsWith('github_'))&&!repo.value.trim()){repo.focus();return toast('Укажите публичный репозиторий.')}
    if(list.includes('ssh_read')&&!node.value.trim()){node.focus();return toast('Укажите ID зарегистрированного узла.')}
    if(list.some(x=>x.startsWith('github_')||x==='ssh_read')&&!confirm('Разрешить инструменты для выбранных внешних целей? Каждый запрос потребует отдельного подтверждения.'))return;
    submit.disabled=true;
    try{
      await api('ext.policy',{revision,allow:list,repo:repo.value.trim(),node:node.value.trim()});
      if(view.isConnected)await go('project');
    }catch(error){toast(explain(error));submit.disabled=false}
  }
  const submit=button('Сохранить доступ',save,'primary');submit.id='project-save';
  const reset=button('Снять все отметки',()=>{for(const box of boxes.values())box.checked=false},'ghost');
  const settings=el('details',{open:!enabled.length},el('summary',{},`Разрешения проекта · ${allow.length}`),
    stack(muted('Включите нужные действия. В чате, команде и задании агента вы сами выбираете, какие из них показать модели.'),
      grid,muted('Код в терминале может читать весь проект и историю Git. Запись файлов разрешается отдельно. При изменении доступа прежние подтверждения утратят силу.'),row(submit,reset)));
  view.append(panel(settings));
  if(!enabled.length)return;
  const picker=select('project-tool',Object.fromEntries(enabled.map(t=>[t,names[t]])));
  const args=stack(),result=stack(),tip=muted('');result.id='project-result';
  let fields={};
  function update(){
    const name=picker.value;
    const spec=policy.tools.find(t=>t.name===name);
    fields={};args.replaceChildren();result.replaceChildren();
    tip.textContent=name.startsWith('github_')?'GitHub · '+policy.repo:name==='ssh_read'?'SSH · '+policy.node:
      name==='file_create'?'Если файл уже есть, он останется без изменений.':
      name==='git_commit'?'Коммит всех изменений в локальном репозитории. Публикации не будет.':
      name==='terminal_run'||name==='process_start'?'Без сети, записи и запуска дочерних программ. В sh доступны встроенные команды.':'';
    tip.hidden=!tip.textContent;
    for(const key of spec.inputSchema.required){
      const id='arg-'+key;
      let control;
      if(key==='runtime')control=select(id,{python:'Python 3',node:'Node.js',sh:'sh'});
      else if(key==='capability')control=select(id,{heartbeat:'Доступность',memory_available_kib:'Свободная память · КиБ'});
      else if(['source','text','old','new'].includes(key))control=el('textarea',{id,rows:key==='source'?6:4,spellcheck:false,required:['source','old'].includes(key)});
      else if(key==='number'){control=input(id,'number');control.min=1;control.max=2147483647}
      else control=input(id,'text',name==='file_list'?'.':'');
      if(key==='path')control.placeholder='src/main.py';
      fields[key]=control;args.append(field(labels[key],control));
    }
  }
  const review=button('Проверить действие',async()=>{
    const values={};
    for(const [key,control] of Object.entries(fields)){
      if(!control.reportValidity())return;
      values[key]=key==='number'?control.valueAsNumber:control.value;
    }
    review.disabled=true;const source=fields;
    try{
      const proposal=await api('ext.propose',{project:revision,tool:picker.value,arguments:values});
      if(fields!==source)return;
      result.replaceChildren(approval(proposal));result.scrollIntoView({block:'nearest'});
    }catch(e){toast(explain(e))}finally{review.disabled=false}
  },'primary');
  review.id='project-review';
  picker.onchange=update;args.oninput=()=>{fields={...fields};result.replaceChildren()};update();
  view.append(div('project-work',panel(h('Действие'),field('Инструмент',picker),tip,args,row(review)),result));
}
