const input=document.querySelector('#tool-filter');
if(input){const rows=[...document.querySelectorAll('[data-tool]')];input.addEventListener('input',()=>{let n=0;const q=input.value.toLowerCase().trim();for(const row of rows){row.hidden=!row.dataset.tool.includes(q);if(!row.hidden)n++;}document.querySelector('#tool-count').textContent=n+' tools';});}
for(const button of document.querySelectorAll('[data-method]'))button.addEventListener('click',()=>{
  for(const other of document.querySelectorAll('[data-method]'))other.setAttribute('aria-pressed',String(other===button));
  for(const panel of document.querySelectorAll('[data-panel]'))panel.hidden=panel.dataset.panel!==button.dataset.method;
  document.querySelector('.copy-status').textContent='';
});
for(const button of document.querySelectorAll('[data-copy]'))button.addEventListener('click',async()=>{
  const el=document.getElementById(button.dataset.copy),text=el.innerText,status=document.querySelector('.copy-status');
  try{await navigator.clipboard.writeText(text);status.textContent='Copied.';}
  catch{const selection=window.getSelection(), range=document.createRange();range.selectNodeContents(el);selection.removeAllRanges();selection.addRange(range);status.textContent='Text selected. Copy using your keyboard.';}
});
for(const sample of document.querySelectorAll('.schema-sample'))sample.addEventListener('toggle',()=>{if(sample.open){for(const other of document.querySelectorAll('.schema-sample[open]'))if(other!==sample)other.open=false;}});
