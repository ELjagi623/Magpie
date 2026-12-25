// 选片的统一快捷键（第二轮 P8）。焦点在输入框里、或有对话框开着时不响应。
// 打标按键（第二轮 P9）和保留 K（第二轮 P11）在全屏和列表里都有效；哪个键是什么动作见 mark-rules.js，作用于
// 哪些文件见 marks.js 的 markTargets()。
//
// 列表里的方向键、Ctrl+空格等选择操作在 grid.js；焦点不在列表上时这里转给它。
'use strict';

/** 正在打字（这时按键归输入框）。勾选框、单选钮不算。 */
function isTyping(node) {
  if (!node || node === document.body) return false;
  if (node.isContentEditable) return true;
  if (node.tagName === 'TEXTAREA' || node.tagName === 'SELECT') return true;
  return node.tagName === 'INPUT' && !['checkbox', 'radio', 'button', 'submit'].includes(node.type);
}

/** 用键盘走到按钮、勾选框上时，空格和回车仍然按它自己的意思。鼠标点过的不算。 */
const keyboardOnControl = (node) => !!node?.matches?.('button:focus-visible, input:focus-visible, a:focus-visible');

function onGlobalKey(e) {
  if (e.isComposing || document.querySelector('.modal:not(.hidden)')) return;
  if (!viewer.open && cull.section !== 'cull') return;
  if (isTyping(e.target)) return;
  const plain = !e.ctrlKey && !e.metaKey && !e.altKey;
  const consume = () => {
    e.preventDefault();
    e.stopPropagation();
  };

  if (markMenuOpen() && e.key === 'Escape') {
    consume();
    closeMarkMenu();
    return;
  }
  // K：保留 / 取消保留（第二轮 P11，失焦筛查）。不写进照片。
  if (plain && !e.shiftKey && (e.key === 'k' || e.key === 'K')) {
    consume();
    if (!e.repeat) toggleKeep();
    return;
  }
  const mark = MarkRules.actionFor(e);
  if (mark) {
    consume();
    // 按住不放不要连发（一次就可能是几百个文件）。
    if (!e.repeat) applyMarkAction(mark);
    return;
  }

  // Delete：删除到回收站（先弹确认框）。Alt+Delete 是「拒绝」，上面已经处理。
  if (e.key === 'Delete' && plain && !e.shiftKey) {
    consume();
    if (!e.repeat) openDeleteDialog();
    return;
  }

  if (viewer.open) {
    if (e.key === ' ' || e.key === 'Escape') {
      consume();
      // 按住不放不要来回进出。
      if (!e.repeat) closeViewer();
    } else if (plain && (e.key === 'ArrowLeft' || e.key === 'ArrowRight')) {
      consume();
      viewerStep(e.key === 'ArrowLeft' ? -1 : 1);
    } else if (e.key !== 'Tab' && e.key !== 'Enter') {
      // 别让下面的列表跟着动。
      consume();
    }
    return;
  }

  if (e.key === ' ' && plain && !e.shiftKey) {
    if (keyboardOnControl(e.target)) return;
    consume();
    if (e.repeat) return;
    const grid = cull.grid;
    const path = grid.focus ?? grid.items.find((it) => grid.selected.has(it.path))?.path;
    if (path != null) openViewer(path);
    return;
  }
  // 以下只在焦点不在列表上时处理（在列表上时列表自己处理）。
  if (cull.grid.view.contains(e.target)) return;
  if ((e.ctrlKey || e.metaKey) && e.key.toLowerCase() === 'a') {
    consume();
    cull.grid.selectAll();
    return;
  }
  if (e.target === document.body && plain) cull.grid.onKey(e);
}

function bindCullKeys() {
  // 捕获阶段：要在按钮、勾选框自己的默认动作和列表的处理之前决定。
  document.addEventListener('keydown', onGlobalKey, true);
}
