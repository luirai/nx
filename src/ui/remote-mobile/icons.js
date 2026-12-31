const paths = {
  windows: '<path fill="#0984ed" stroke="none" d="M1 1h10.45v10.45H1zm11.55 0H23v10.45H12.55zM1 12.55h10.45V23H1zm11.55 0H23V23H12.55z"/>',
  adjust: '<path d="M3 5h3m4 0h11M3 12h11m4 0h3M3 19h5m4 0h9"/><circle cx="8" cy="5" r="2"/><circle cx="16" cy="12" r="2"/><circle cx="10" cy="19" r="2"/>',
  insertText: '<path d="M12 19V5m-6 6 6-6 6 6"/>',
  history: '<path d="M3 5v5h5M3.4 10a9 9 0 1 1 2 8M12 7v5l3.5 2"/>',
  grip: '<path stroke-width="3" d="M9 6h.1M15 6h.1M9 12h.1M15 12h.1M9 18h.1M15 18h.1"/>',
  arrow: '<path d="M3.5 12h17M13 4.5l7.5 7.5-7.5 7.5"/>',
  backspace: '<path d="M9 4.5h10.5a2.5 2.5 0 0 1 2.5 2.5v10a2.5 2.5 0 0 1-2.5 2.5H9a2 2 0 0 1-1.6-.8L2 12l5.4-6.7A2 2 0 0 1 9 4.5Z"/><path d="m11 9 6 6m0-6-6 6"/>',
  reorder: '<path d="M5 7.5h14M5 12h14M5 16.5h14"/>',
  remove: '<path d="M4 6h16m-14 0 1 15h10l1-15M9 6V3h6v3m-5 4v7m4-7v7"/>',
  back: '<path d="m14 6-6 6 6 6"/>',
  next: '<path d="m9 6 6 6-6 6"/>',
  info: '<circle cx="12" cy="12" r="9"/><path d="M12 11v5m0-8h.01"/>',
  up: '<path d="m6 14 6-6 6 6"/>',
  down: '<path d="m6 9 6 6 6-6"/>',
  close: '<path d="m6 6 12 12M18 6 6 18"/>',
  add: '<path d="M12 5v14M5 12h14"/>',
  list: '<rect x="3" y="4" width="18" height="16" rx="3"/><path d="M7 9h10M7 15h10"/>',
  clipboard: '<rect x="8" y="2.5" width="8" height="5" rx="2"/><path d="M8 5H6a2 2 0 0 0-2 2v12a2 2 0 0 0 2 2h12a2 2 0 0 0 2-2V7a2 2 0 0 0-2-2h-2M8 12h8m-8 4h5"/>',
  window: '<rect x="3" y="4" width="18" height="16" rx="3"/><path d="M3 9h18"/>',
  bell: '<path d="M5.5 10a6.5 6.5 0 0 1 13 0c0 3 1 4.5 2 6a.7.7 0 0 1-.6 1H4.1a.7.7 0 0 1-.6-1c1-1.5 2-3 2-6Zm4.5 10a2.8 2.8 0 0 0 4 0M12 2v1"/>',
  account: '<circle cx="12" cy="7.5" r="4"/><path d="M4 21a8 7 0 0 1 16 0"/>',
  desktop: '<rect x="3" y="4" width="18" height="13" rx="3"/><path d="M8 21h8m-4-4v4"/>',
  updown: '<path d="m8 9 4-4 4 4m-8 6 4 4 4-4"/>',
  scan: '<path d="M8 3H5a2 2 0 0 0-2 2v3m13-5h3a2 2 0 0 1 2 2v3m0 8v3a2 2 0 0 1-2 2h-3m-8 0H5a2 2 0 0 1-2-2v-3m2-4h14"/><path d="M8 8h2m4 0h2m-8 8h2m4 0h2"/>',
  settings: '<circle cx="12" cy="12" r="3"/><path d="m10 3-.6 2.4-2 .9-2.2-1.2-2 3.4 1.8 1.7v2.5l-1.8 1.7 2 3.4 2.2-1.2 2 .9.6 2.5h4l.6-2.5 2-.9 2.2 1.2 2-3.4-1.8-1.7v-2.5l1.8-1.7-2-3.4-2.2 1.2-2-.9L14 3Z"/>',
  search: '<circle cx="10.25" cy="10.25" r="6.9"/><path d="m15.5 15.5 4.6 4.6"/>',
  copy: '<rect x="8" y="8" width="12" height="13" rx="2"/><path d="M15 5V4a1 1 0 0 0-1-1H5a2 2 0 0 0-2 2v10a1 1 0 0 0 1 1h1"/>',
  fileAdd: '<path d="m20.5 11.5-8.9 8.9a6 6 0 0 1-8.5-8.5l9.2-9.1a4 4 0 0 1 5.6 5.6L8.6 17.7a2 2 0 0 1-2.8-2.8l8.6-8.6"/>',
  shrink: '<path d="M3 9h4a2 2 0 0 0 2-2V3m6 0v4a2 2 0 0 0 2 2h4M3 15h4a2 2 0 0 1 2 2v4m6 0v-4a2 2 0 0 1 2-2h4"/>',
  moon: '<path d="M20.8 14.7A9 9 0 0 1 9.3 3.2a9 9 0 1 0 11.5 11.5Z"/>',
  sun: '<circle cx="12" cy="12" r="4"/><path d="M12 2.5v2m0 15v2M2.5 12h2m15 0h2M5.3 5.3l1.4 1.4m10.6 10.6 1.4 1.4m0-13.4-1.4 1.4M6.7 17.3l-1.4 1.4"/>',
  theme: '<circle cx="12" cy="12" r="8"/><path fill="currentColor" stroke="none" d="M12 4a8 8 0 0 1 0 16Z"/>',
  network: '<circle cx="12" cy="12" r="9"/><ellipse cx="12" cy="12" rx="4" ry="9"/><path d="M3 12h18"/>',
  keyboard: '<rect x="2.5" y="5" width="19" height="14" rx="3"/><path d="M7 10h.01M10.33 10h.01M13.67 10h.01M17 10h.01M7 14h10"/>',
  shortcuts: '<path d="M9 9V6a3 3 0 1 0-3 3h12a3 3 0 1 0-3-3v12a3 3 0 1 0 3-3H6a3 3 0 1 0 3 3Z"/>',
  file: '<path d="M13 3H6a2 2 0 0 0-2 2v14a2 2 0 0 0 2 2h12a2 2 0 0 0 2-2V10Z"/><path d="M13 3v7h7m-12 5h8"/>',
  more: '<g stroke="none" fill="currentColor"><circle cx="5" cy="12" r="2.35"/><circle cx="12" cy="12" r="2.35"/><circle cx="19" cy="12" r="2.35"/></g>',
  restore: '<path d="M3 5v6h6M3.5 10a9 9 0 1 1 2 8"/><path d="M12 7v5l3 2"/>',
  refresh: '<path class="sync-action" d="M2.65 8.15 A6.4 6.4 0 0 1 14.57 5.85 L15.1 6.8 M15.1 4.6 V6.8 H12.9 M15.35 9.85 A6.4 6.4 0 0 1 3.43 12.15 L2.9 11.2 M2.9 13.4 V11.2 H5.1"/><path class="sync-loading" d="M15 9a6 6 0 1 1-6-6"/>',
  view: '<path d="M3 12s3-7 9-7 9 7 9 7-3 7-9 7-9-7-9-7Z"/><circle cx="12" cy="12" r="2.5"/>',
  full: '<path d="M8 3H5a2 2 0 0 0-2 2v3m13-5h3a2 2 0 0 1 2 2v3M3 16v3a2 2 0 0 0 2 2h3m13-5v3a2 2 0 0 1-2 2h-3"/>',
  launch: '<path d="M6 18 18 6M7 6h11v11"/>',
  leave: '<path d="M11 4H5a1 1 0 0 0-1 1v14a1 1 0 0 0 1 1h6M10 12h11m-4-4 4 4-4 4"/>',
  edit: '<path d="m14 5 5 5M4 20l4-.7L20 7l-4-4L4.7 15Z"/>',
  play: '<path d="M8.5 5.8a.8.8 0 0 1 1.2-.7l9.2 6.2a.8.8 0 0 1 0 1.4l-9.2 6.2a.8.8 0 0 1-1.2-.7Z"/>',
  check: '<path d="m5 12 4 4L19 6"/>',
};

export function icon(name) {
  const node = document.createElementNS('http://www.w3.org/2000/svg', 'svg');
  node.classList.add('ico');
  node.setAttribute('viewBox', name==='refresh'?'0 0 18 18':'0 0 24 24');
  node.setAttribute('aria-hidden', 'true');
  node.setAttribute('fill', 'none');
  node.setAttribute('stroke', 'currentColor');
  node.setAttribute('stroke-width', name==='refresh'?'1.55':'2.45');
  if(name==='refresh')node.style.strokeWidth='1.55';
  node.setAttribute('stroke-linecap', 'round');
  node.setAttribute('stroke-linejoin', 'round');
  node.innerHTML = paths[name];
  return node;
}

// Shared folded-page silhouettes. Only these fixed marks enter the SVG.
const fileKinds = [
  ['pdf', ['pdf'], '<path stroke-width="1.8" d="M6.5 26v-8h2.2a2.4 2.4 0 0 1 0 4.8H6.5M14 26v-8h1.1a4 4 0 0 1 0 8ZM22 26v-8h4m-4 4h3"/>'],
  ['table', ['csv','tsv','xls','xlsx','ods'], '<rect x="8" y="15" width="16" height="13" rx="1.5"/><path d="M8 19.5h16M8 24h16m-10-8v11"/>'],
  ['document', ['doc','docx','txt','md','rtf','odt'], '<path d="M8 16h16M8 21.5h16M8 27h10"/>'],
  ['slides', ['ppt','pptx','odp'], '<rect x="7.5" y="14.5" width="17" height="11" rx="1.5"/><path d="m12 30 4-4 4 4m-8-9 3-3 3 3 3-3"/>'],
  ['archive', ['zip','7z','rar','tar','gz','bz2','xz'], '<path d="M12 1v3h3v3h-3v3h3v3h-3v3h3v3"/><rect x="11" y="19" width="7" height="9" rx="2"/><path d="M14 25h1"/>'],
  ['code', ['js','jsx','ts','tsx','py','rs','java','c','cpp','h','go','html','css','json','xml','sh','sql'], '<path d="m10.5 17-4 4.5 4 4.5m11-9 4 4.5-4 4.5M14 28l4-13"/>'],
];
export function fileIcon(name) {
  const suffix = name.includes('.') ? name.split('.').pop().toLowerCase() : '';
  const [kind,,symbol] = fileKinds.find(([,types]) => types.includes(suffix)) || ['file',[], '<path d="M10 21h12m-12 5h8"/>'];
  const node = icon('file');
  node.dataset.kind = kind;
  node.setAttribute('viewBox','0 0 32 36');
  node.innerHTML = '<path fill="currentColor" stroke="none" d="M6 0h13l11 11v21a4 4 0 0 1-4 4H6a4 4 0 0 1-4-4V4a4 4 0 0 1 4-4Z"/>'+
    '<path fill="#fff" opacity=".48" stroke="none" d="M19 0v8a3 3 0 0 0 3 3h8Z"/>'+
    '<g stroke="#fff" stroke-width="2">'+symbol+'</g>';
  return node;
}

export function mountIcons() {
  for (const slot of document.querySelectorAll('[data-icon]')) {
    slot.replaceWith(icon(slot.dataset.icon));
  }
}
