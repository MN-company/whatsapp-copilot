document.documentElement.classList.add('js');
const initSwitch=(buttons,panels,buttonKey,panelKey)=>{
  const bs=[...document.querySelectorAll(buttons)],ps=[...document.querySelectorAll(panels)];
  if(!bs.length)return;
  function select(b){bs.forEach(x=>x.setAttribute('aria-pressed',String(x===b)));ps.forEach(x=>x.hidden=x.dataset[panelKey]!==b.dataset[buttonKey]);}
  bs.forEach(b=>b.addEventListener('click',()=>select(b)));select(bs.find(b=>b.getAttribute('aria-pressed')==='true')||bs[0]);
};
initSwitch('[data-route]','[data-route-panel]','route','routePanel');
initSwitch('[data-method]','[data-panel]','method','panel');
async function copy(el,status){
  const value=el.innerText.trim();
  try{await navigator.clipboard.writeText(value);status.textContent='Copied.';}
  catch{const selection=window.getSelection(),range=document.createRange();range.selectNodeContents(el);selection.removeAllRanges();selection.addRange(range);status.textContent='Text selected. Copy using your keyboard.';}
}
for(const button of document.querySelectorAll('[data-copy]'))button.addEventListener('click',()=>copy(document.getElementById(button.dataset.copy),document.querySelector('.copy-status')));
for(const p of document.querySelectorAll('article pre')){const wrap=document.createElement('div'),b=document.createElement('button'),status=document.createElement('span');wrap.className='code-wrap';b.className='code-copy';b.type='button';b.textContent='Copy';status.className='code-status';status.setAttribute('role','status');p.before(wrap);wrap.append(b,status,p);b.addEventListener('click',()=>copy(p,status));}
const input=document.querySelector('#tool-filter'),mode=document.querySelector('#tool-mode');
if(input&&mode){const rows=[...document.querySelectorAll('[data-tool]')];function filter(){let n=0;const q=input.value.toLowerCase().trim();for(const row of rows){const allowed=mode.value==='all'||mode.value==='compact'&&row.dataset.compact==='true'||mode.value==='readonly'&&row.dataset.readonly==='true';row.hidden=!allowed||!row.dataset.tool.includes(q);if(!row.hidden)n++;}document.querySelector('#tool-count').textContent=n+(n===1?' tool':' tools');document.querySelector('#tool-empty').hidden=n!==0;}
input.addEventListener('input',filter);mode.addEventListener('change',filter);document.querySelector('#tool-clear').addEventListener('click',()=>{input.value='';mode.value='all';filter();input.focus();});
function openTarget(){const id=location.hash.slice(1);const row=document.getElementById(id);if(row&&row.matches('.tool-row')){input.value='';mode.value='all';filter();row.open=true;row.scrollIntoView({block:'start'});}}
addEventListener('hashchange',openTarget);openTarget();}

const docsNav=document.querySelector('.docs-disclosure');
if(docsNav){const wide=matchMedia('(min-width:801px)');const sync=()=>{docsNav.open=wide.matches;};sync();wide.addEventListener('change',sync);}
