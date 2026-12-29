import {el, button} from './control.js?v=__NXV__';
import {icon} from './icons.js?v=__NXV__';
import {announcePill,clearPill,motion} from './surface.js?v=__NXV__';
import {EmblaCarousel} from './vendor.js?v=__NXV__';

const keyGroups = [
  ['功能键', ['Enter', 'Tab', 'Esc', 'Backspace', 'Delete', 'Space', 'Home', 'End', 'PageUp', 'PageDown']],
  ['字母数字', [...'ABCDEFGHIJKLMNOPQRSTUVWXYZ0123456789']],
  ['方向键', ['ArrowLeft', 'ArrowUp', 'ArrowRight', 'ArrowDown']],
  ['F1–F12', Array.from({length: 12}, (_, i) => 'F' + (i + 1))],
];
const arrows = {
  ArrowLeft: ['←', '向左'], ArrowUp: ['↑', '向上'], ArrowRight: ['→', '向右'], ArrowDown: ['↓', '向下'],
};
const modifiers = ['Ctrl', 'Alt', 'Shift', 'Win'];
const mainKeys = new Set(keyGroups.flatMap(([, keys]) => keys));
const defaults = ['Esc', 'Tab', 'Ctrl+C', 'Ctrl+V', 'Alt+Tab', 'Ctrl+Z', 'Enter'];
const labels = new Map(Object.entries({
  'Ctrl+C': '复制', 'Ctrl+V': '粘贴', 'Alt+Tab': '切换窗口', 'Ctrl+Z': '撤销', 'Ctrl+A': '全选',
  'Ctrl+S': '保存', 'Ctrl+X': '剪切', Esc: '退出', Tab: '制表', Enter: '回车', Backspace: '退格',
  Delete: '删除', Space: '空格', ...Object.fromEntries(Object.entries(arrows).map(([key, [, name]]) => [key, name])),
}));
const legacyKeys = new Set([...defaults, 'Tab', 'Backspace', 'Delete', 'Ctrl+Y', 'Ctrl+X', 'Ctrl+A',
  'Ctrl+S', 'PageUp', 'PageDown', 'Home', 'End', 'ArrowLeft', 'ArrowUp', 'ArrowDown', 'ArrowRight']);
const basicKeys = new Set(['Esc', 'Tab', 'Enter', 'Ctrl+C']);
const storage = 'chatgptnx.remote.shortcuts.v2';
const oldStorage = 'chatgptnx.remote.shortcuts.v1';
const limit = 40;

function validChord(chord) {
  const keys = typeof chord === 'string' ? chord.split('+') : [];
  const key = keys.pop();
  return mainKeys.has(key) && modifiers.filter(mod => keys.includes(mod)).join('+') === keys.join('+');
}
function makeDefaults() {
  return defaults.map((value, i) => ({id: 'default-' + i, kind: 'keys', value, name: ''}));
}
function valid(item) {
  return typeof item?.id === 'string' && item.id.length > 0 && item.id.length <= 100 &&
    typeof item.name === 'string' && item.name.length <= 24 && !/[\x00-\x1f]/.test(item.name) &&
    (item.kind === 'keys' ? validChord(item.value) :
      item.kind === 'text' && typeof item.value === 'string' && item.value.trim() &&
        item.value.length <= 100 && !/[\x00-\x1f]/.test(item.value));
}
function read(key, version) {
  try {
    const saved = JSON.parse(localStorage.getItem(key));
    if (saved?.version === version && Array.isArray(saved.items)) return saved.items.slice(0, limit);
  } catch {}
  return null;
}
function write(items) {
  localStorage.setItem(storage, JSON.stringify({version: 2, items}));
}
function withStorageLock(action) {
  return navigator.locks?.request ? navigator.locks.request(storage, action) : Promise.resolve().then(action);
}
function load(persistLegacy = false) {
  const saved = read(storage, 2);
  const legacy = saved === null ? read(oldStorage, 1) : null;
  const items = saved ?? legacy?.map(item => ({
    id: item?.id, kind: item?.kind, name: '', value: item?.kind === 'text' ? item.text : item?.label,
  }));
  if (!items) return makeDefaults();
  const unique = new Set();
  const clean = items.filter(item => {
    if (!valid(item) || unique.has(item.id)) return false;
    unique.add(item.id);
    return true;
  });
  if (legacy && persistLegacy) {
    try { write(clean); } catch {}
  }
  return clean;
}

function mainKeyPicker(trigger, list, field, onChange) {
  const valueLabel = trigger.querySelector('#comboValue');
  const options = new Map();
  let value = 'Enter', active;
  function set(key) {
    options.get(value).setAttribute('aria-selected', 'false');
    value = key;
    options.get(value).setAttribute('aria-selected', 'true');
    valueLabel.textContent = arrows[key]?.[1] ?? key;
  }
  function close(restore = false) {
    if (list.hidden) return;
    list.hidden = true;
    trigger.setAttribute('aria-expanded', 'false');
    if (restore) trigger.focus({preventScroll: true});
  }
  function focus(option) {
    if (active) active.tabIndex = -1;
    active = option;
    active.tabIndex = 0;
    active.focus();
  }
  function open() {
    list.hidden = false;
    trigger.setAttribute('aria-expanded', 'true');
    focus(options.get(value));
    motion(list, [{opacity: .6}, {opacity: 1}], '--dur-press');
  }
  for (const [label, keys] of keyGroups) {
    const group = el('key-group');
    group.setAttribute('role', 'group');
    group.setAttribute('aria-label', label);
    const heading = el('key-group-title', label);
    heading.setAttribute('aria-hidden', 'true');
    group.append(heading);
    for (const key of keys) {
      const [text, spoken] = arrows[key] ?? [key, key];
      const option = button('key-chip', text, () => {
        set(key);
        onChange();
        close(true);
      });
      option.setAttribute('role', 'option');
      option.setAttribute('aria-selected', String(key === value));
      if (text !== spoken) option.setAttribute('aria-label', spoken);
      option.tabIndex = -1;
      options.set(key, option);
      group.append(option);
    }
    list.append(group);
  }
  const ordered = [...options.values()];
  trigger.onclick = () => list.hidden ? open() : close(true);
  trigger.addEventListener('keydown', event => {
    if (event.key !== 'ArrowDown' && event.key !== 'ArrowUp') return;
    event.preventDefault();
    open();
  });
  list.addEventListener('keydown', event => {
    let index = ordered.indexOf(event.target);
    switch (event.key) {
      case 'ArrowLeft': case 'ArrowUp': index--; break;
      case 'ArrowRight': case 'ArrowDown': index++; break;
      case 'Home': index = 0; break;
      case 'End': index = ordered.length - 1; break;
      default: return;
    }
    event.preventDefault();
    focus(ordered[Math.max(0, Math.min(index, ordered.length - 1))]);
  });
  field.addEventListener('keydown', event => {
    if (event.key !== 'Escape' || list.hidden) return;
    event.preventDefault();
    event.stopPropagation();
    close(true);
  });
  field.addEventListener('focusout', event => {
    if (!field.contains(event.relatedTarget)) close();
  });
  return {get value() { return value; }, set, close};
}

function shortcutRail(viewport) {
  const track = viewport.firstElementChild;
  const reduce = matchMedia('(prefers-reduced-motion: reduce)');
  let carousel, index = 0;
  // A swipe may produce no click at all. Never let it consume the next
  // keyboard or accessibility click (detail === 0).
  let down, dragged = false;
  viewport.addEventListener('pointerdown', event => {
    down = carousel && event.isPrimary ? event : null;
    dragged = false;
  });
  viewport.addEventListener('pointermove', event => {
    if (down?.pointerId === event.pointerId && Math.hypot(event.clientX - down.clientX, event.clientY - down.clientY) > 8)
      dragged = true;
  });
  viewport.addEventListener('click', event => {
    if (event.detail && dragged) {
      event.preventDefault();
      event.stopPropagation();
    }
  }, true);
  function edges(api) {
    const progress = api.scrollProgress();
    viewport.toggleAttribute('data-before', progress > .001);
    viewport.toggleAttribute('data-after', progress < .999);
  }
  function destroy() {
    if (!carousel) return;
    index = carousel.selectedScrollSnap();
    carousel.destroy();
    down = null;
    carousel = null;
    viewport.removeAttribute('data-before');
    viewport.removeAttribute('data-after');
  }
  function sync() {
    destroy();
    // Both the Fn row and its keyboard collapse to zero width.
    if (!window.ResizeObserver || !viewport.clientWidth || track.scrollWidth <= viewport.clientWidth + 1) return;
    viewport.scrollLeft = 0;
    carousel = EmblaCarousel(viewport, {
      align: 'start', containScroll: 'trimSnaps', startIndex: index,
      dragThreshold: Infinity, skipSnaps: true, watchResize: false, watchSlides: false,
      breakpoints: {'(prefers-reduced-motion: reduce)': {duration: 0}},
    });
    carousel.on('scroll', edges).on('reInit', edges).on('pointerUp', api => {
      // Drag release has its own momentum, independent of the API duration.
      if (reduce.matches) api.scrollTo(api.selectedScrollSnap(), true);
    });
    edges(carousel);
  }
  if (window.ResizeObserver) new ResizeObserver(sync).observe(viewport);
  return {track, destroy, sync};
}

export function shortcuts(execute) {
  const $ = id => document.getElementById(id);
  const form = $('addShortcut'), name = $('shortcutName'), phrase = $('phrase');
  const modifierRow = $('shortcutModifiers'), keyField = $('shortcutKeyField');
  const keyPicker = mainKeyPicker($('combo'), $('comboKeys'), keyField, preview);
  const manager = $('shortcutSheet'), list = $('items'), add = $('newShortcut');
  manager.addEventListener('sheetclose', () => keyPicker.close());
  manager.addEventListener('sheetopen', () => {
    done();
    manager.querySelector('.sh-body').scrollTop = 0;
  });
  const controls = [...modifierRow.querySelectorAll('button')];
  const kinds = [...$('shortcutKind').querySelectorAll('button')];
  const status = $('shortcutStatus');
  const rail = shortcutRail($('keys'));
  let items = load(), editing = null, kind = 'keys', caps = {}, enabled = false, saving = false;
  if (read(storage, 2) === null && read(oldStorage, 1) !== null)
    withStorageLock(() => { items = load(true); render(); }).catch(() => {});
  addEventListener('storage', event => {
    if (event.storageArea !== localStorage || (event.key !== storage && event.key !== null)) return;
    items = load();
    render();
  });
  const unsupported = item => item.kind==='keys' && item.value.split('+').includes('Win');
  const title = item => (item.name || item.value)+(unsupported(item)?'（不可用）':'');
  const supported = item => !unsupported(item) && (item.kind === 'text' || caps.customKeys ||
    (caps.extendedKeys ? legacyKeys : basicKeys).has(item.value));
  function message(text) {
    if(text)announcePill({key:'shortcut',text});
    else clearPill('shortcut');
    status.textContent = text;
    status.hidden = !text;
  }
  function action(graphic, label, click) {
    const b = button('icon-button', '', click);
    b.setAttribute('aria-label', label);
    b.append(icon(graphic));
    return b;
  }
  function attempt(item, e) {
    if (enabled && supported(item) && execute(item, e) && e.currentTarget.matches('.quick-cap'))
      motion(e.currentTarget,[{opacity:.7},{opacity:1}],'--dur-press');
  }
  // Fixed desktop editing controls stay outside the user-sorted shortcut rail.
  $('arrowKeys').setAttribute('aria-label', '电脑方向与删除键');
  const editingKeys = [
    ['ArrowLeft', '向左'], ['ArrowUp', '向上'], ['ArrowDown', '向下'], ['ArrowRight', '向右'],
    ['Backspace', '电脑退格，删除光标前的字符'], ['Delete', '电脑向后删除，删除光标后的字符'],
    ['Ctrl+A', '全选电脑输入框内容'],
  ].map(([value, label]) => {
    const item = {kind: 'keys', value};
    const key = button('quick-cap', '', e => attempt(item, e));
    key.dataset.key = value;
    key.setAttribute('aria-label', label);
    key.title = label;
    if (value === 'Ctrl+A') {
      key.id = 'selectAll';
      key.textContent = '全选';
      $('keys').before(key);
    } else {
      key.append(icon(arrows[value] ? 'arrow' : 'backspace'));
      $('arrowKeys').append(key);
    }
    return {key, item};
  });
  function render() {
    $('shortcutCount').textContent = items.length + ' 项';
    for (const {key, item} of editingKeys) key.disabled = !enabled || !supported(item);
    rail.destroy();
    rail.track.replaceChildren();
    for (const item of items) {
      const cap = button('quick-cap', title(item), e => attempt(item, e));
      if (item.kind === 'keys') cap.dataset.key = item.value;
      cap.disabled = !enabled || !supported(item);
      cap.title = title(item);
      rail.track.append(cap);
    }
    $('keys').hidden = !items.length;
    rail.sync();
    rows();
  }
  function rows() {
    list.replaceChildren();
    const group = items.filter(item => item.kind === kind);
    group.forEach((item, index) => {
      const row = el('shortcut-row');
      const label = title(item);
      const handle = action('reorder', '排序 ' + label, null);
      const more = action('more', '更多 ' + label, toggle);
      const actions = el('shortcut-actions');
      const test = action('play', '测试 ' + label, e => attempt(item, e));
      const up = action('up', '上移 ' + label, () => move(item, group[index - 1]));
      const down = action('down', '下移 ' + label, () => move(item, group[index + 1]));
      test.disabled = !enabled || !supported(item);
      up.disabled = index === 0;
      down.disabled = index === group.length - 1;
      actions.hidden = true;
      actions.append(test, action('edit', '编辑 ' + label, () => edit(item)), up, down,
        action('remove', '删除 ' + label, () => save(latest => latest.filter(entry => entry.id !== item.id))));
      function toggle() {
        actions.hidden = !actions.hidden;
        for (const node of [more, handle]) node.setAttribute('aria-expanded', String(!actions.hidden));
        if (!actions.hidden) {
          actions.scrollIntoView({block: 'nearest'});
          reveal(actions);
        }
      }
      handle.classList.add('reorder');
      handle.onclick = e => { if (!e.detail || !moved) toggle(); };
      more.setAttribute('aria-expanded', 'false');
      const detail = button('shortcut-label', '', () => edit(item));
      const caption = kind === 'keys' ? item.name || labels.get(item.value) : item.name;
      detail.append(el('chord', item.value, 'span'), el('key-title', caption, 'span'));
      detail.title = item.value;
      detail.setAttribute('aria-label', '修改 ' + label);
      row.append(handle, detail, more, actions);
      list.append(row);

      // Only the handle owns a drag. Other contacts can scroll long lists.
      let start, moved;
      handle.onpointerdown = e => {
        if (!e.isPrimary || e.button !== 0) return;
        handle.setPointerCapture(e.pointerId);
        moved = false;
        start = e.clientY;
      };
      handle.onpointermove = e => {
        if (!handle.hasPointerCapture(e.pointerId) || Math.abs(e.clientY - start) < 5 && !moved) return;
        moved = true;
        row.classList.add('moving');
        row.style.transform = 'translateY(' + (e.clientY - start) + 'px)';
      };
      handle.onlostpointercapture = () => {
        row.classList.remove('moving');
        row.style.transform = '';
      };
      handle.onpointerup = e => {
        if (!moved || !handle.hasPointerCapture(e.pointerId)) return;
        const targets = [...list.children];
        let to = index;
        targets.forEach((target, i) => {
          if (i === index) return;
          const rect = target.getBoundingClientRect(), middle = rect.y + rect.height / 2;
          if (i < index && e.clientY < middle) to = Math.min(to, i);
          if (i > index && e.clientY > middle) to = Math.max(to, i);
        });
        if (to !== index) move(item, group[to]);
      };
    });
    if (!group.length) list.append(button('empty-shortcuts', kind === 'text' ? '添加快捷短语' : '添加组合键', () => edit(null)));
  }
  function reveal(node) {
    motion(node, [{opacity: .3, transform: 'translateY(9px)'}, {opacity: 1, transform: 'none'}], '--dur-sheet', '--ease-spring');
  }
  async function save(change) {
    if (saving) return false;
    saving = true;
    try {
      return await withStorageLock(() => {
        const latest = load();
        const next = change(latest);
        if (!next) {
          items = latest;
          render();
          return false;
        }
        write(next);
        items = next;
        message('');
        render();
        return true;
      });
    } catch { message('快捷键保存失败'); return false; }
    finally { saving = false; }
  }
  async function move(item, target) {
    if (!target) return;
    const saved = await save(latest => {
      const from = latest.findIndex(entry => entry.id === item.id);
      const to = latest.findIndex(entry => entry.id === target.id);
      if (from < 0 || to < 0) return;
      const next = [...latest];
      const [moving] = next.splice(from, 1);
      next.splice(to, 0, moving);
      return next;
    });
    if (!saved) return;
    const index = items.filter(entry => entry.kind === kind).findIndex(entry => entry.id === item.id);
    const row = list.children[index];
    row?.querySelector('.reorder')?.focus({preventScroll:true});
    if (row) {
      row.scrollIntoView({block:'nearest'});
      reveal(row);
    }
  }
  function done() {
    editing = null;
    form.hidden = true;
    add.hidden = list.hidden = $('restore').hidden = false;
    showKind(kind);
    rows();
  }
  function edit(item) {
    form.hidden = false;
    add.hidden = list.hidden = $('restore').hidden = true;
    manager.querySelector('.sh-body').scrollTop = 0;
    reveal(form);
    editing = item;
    const keys = item?.kind === 'keys' ? item.value.split('+') : [];
    keyPicker.set(keys.pop() || 'Enter');
    name.value = item?.name || '';
    phrase.value = item?.kind === 'text' ? item.value : '';
    for (const b of controls) b.setAttribute('aria-pressed', String(keys.includes(b.textContent)));
    $('saveShortcut').firstElementChild.textContent = item ? '保存' : '添加';
    showKind(item?.kind ?? kind);
    if (item && unsupported(item)) message('Win 组合键不可用，请重新选择按键');
  }
  function showKind(next) {
    keyPicker.close();
    kind = next;
    const text = kind === 'text';
    phrase.hidden = !text;
    keyField.hidden = modifierRow.hidden = text;
    for (const b of kinds) b.setAttribute('aria-pressed', String(b.dataset.kind === kind));
    message('');
    preview();
  }
  const selectedKeys = () => [...controls.filter(b => b.getAttribute('aria-pressed') === 'true')
    .map(b => b.textContent), keyPicker.value];
  function preview() {
    $('shortcutPreview').textContent = kind === 'keys' ? selectedKeys().join(' + ') : phrase.value;
  }
  for (const b of kinds) b.onclick = () => {
    if (kind === b.dataset.kind) return;
    showKind(b.dataset.kind);
    if (form.hidden) { rows(); reveal(list); }
    else reveal(form);
  };
  for (const b of controls) b.onclick = () => {
    b.setAttribute('aria-pressed', String(b.getAttribute('aria-pressed') !== 'true'));
    preview();
  };
  phrase.oninput = preview;
  add.onclick = () => edit(null);
  $('clearShortcut').onclick = done;
  $('restore').onclick = async () => {
    if (confirm('恢复默认快捷键？现有自定义项将被替换。') && await save(makeDefaults)) done();
  };
  form.onsubmit = async e => {
    e.preventDefault();
    const original = editing;
    const item = {
      id: original?.id ?? crypto.getRandomValues(new Uint32Array(3)).join('-'),
      kind,
      name: name.value.trim(),
      value: kind === 'keys' ? selectedKeys().join('+') : phrase.value.trim(),
    };
    if (unsupported(item) || (original && unsupported(original) && kind === 'keys' &&
        item.value === original.value.split('+').filter(key => key !== 'Win').join('+')))
      return message('Win 组合键不可用，请重新选择按键');
    if (!valid(item)) return message(kind === 'keys' ? '请输入有效的快捷键' : '请输入有效的单行短语');
    if (await save(latest => {
      if (!original && latest.length >= limit) return message('最多保存 40 项');
      if (latest.some(entry => entry.id !== original?.id && entry.kind === item.kind && entry.value === item.value))
        return message('该快捷键已存在');
      if (!original) return [...latest, item];
      const current = latest.find(entry => entry.id === original.id);
      if (!current || ['kind', 'name', 'value'].some(key => current[key] !== original[key]))
        return message('该快捷项已在其他页面修改，请重新打开后编辑');
      return latest.map(entry => entry === current ? item : entry);
    })) done();
  };
  render();
  return {capabilities(next, active) {
    if (enabled === active && caps.customKeys === next.customKeys && caps.extendedKeys === next.extendedKeys) return;
    caps = next;
    enabled = active;
    render();
  }};
}
