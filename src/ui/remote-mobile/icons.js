const page = '<path d="M13.5 2H6a2 2 0 0 0-2 2v16a2 2 0 0 0 2 2h12a2 2 0 0 0 2-2V8.5Z"/><path d="M13.5 2v5a1.5 1.5 0 0 0 1.5 1.5h5"/>';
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
  file: page,
  pdf: page + '<path stroke-width="1.25" d="M7 17.5V13h1.2a1.35 1.35 0 0 1 0 2.7H7m4 1.8V13h.7a2.25 2.25 0 0 1 0 4.5Zm4.4 0V13h2m-2 2h1.5"/>',
  table: page + '<g stroke-width="1.35"><rect x="7.5" y="11.5" width="9" height="7" rx="1"/><path d="M8 15h8m-5-3v6"/></g>',
  document: page + '<path d="M8 11.5h8M8 15h8m-8 3.5h5"/>',
  archive: page + '<path d="M9 3v1h1.8v2H9v2h1.8v2H9v2"/><rect x="8" y="13" width="4" height="5" rx="1"/>',
  code: page + '<path stroke-width="1.5" d="m9 13-2 2.5L9 18m6-5 2 2.5-2 2.5m-4 1 2-7"/>',
  more: '<g stroke="none" fill="currentColor"><circle cx="5" cy="12" r="2.35"/><circle cx="12" cy="12" r="2.35"/><circle cx="19" cy="12" r="2.35"/></g>',
  refresh: '<g class="sync-action"><path d="M20.4 9a8.8 8.8 0 1 0 .2 5.2M20.4 3v6h-6"/></g><path class="sync-loading" d="M20 12a8 8 0 1 1-8-8"/>',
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
  node.setAttribute('viewBox', '0 0 24 24');
  node.setAttribute('aria-hidden', 'true');
  node.setAttribute('fill', 'none');
  node.setAttribute('stroke', 'currentColor');
  node.setAttribute('stroke-width', '2.45');
  node.setAttribute('stroke-linecap', 'round');
  node.setAttribute('stroke-linejoin', 'round');
  node.innerHTML = paths[name];
  return node;
}

// Only static glyphs enter the SVG. The file name stays in the text node.
export function fileIcon(name) {
  const suffix = name.includes('.') ? name.split('.').pop().toLowerCase() : '';
  const kind = fileKinds.find(([,types]) => types.includes(suffix))?.[0] || 'file';
  return icon(kind);
}

const fileKinds = [
  ['pdf', ['pdf']],
  ['table', ['csv','tsv','xls','xlsx','ods']],
  ['document', ['doc','docx','txt','md','rtf','odt']],
  ['archive', ['zip','7z','rar','tar','gz','bz2','xz']],
  ['code', ['js','jsx','ts','tsx','py','rs','java','c','cpp','h','go','html','css','json','xml','sh','sql']],
];

export function mountIcons() {
  for (const slot of document.querySelectorAll('[data-icon]')) {
    slot.replaceWith(icon(slot.dataset.icon));
  }
}
