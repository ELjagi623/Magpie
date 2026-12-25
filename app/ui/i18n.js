// 前端文案的中英文支持。语言文件 locales/{zh,en}.js 填充 window.LOCALES。
// 用法：T('键') 或 T('键', { count: 3 })，对应语言文件里的 {count}。键不存在时返回键名。
// 用户可见文字一律走这里，中英两份都写（scripts/i18n-lint.mjs 检查）。
// 默认英文（R17.1）；启动时按 init_state().language 设置，设置页里可以切换（app.js 的 changeLanguage）。
'use strict';

(function () {
  let current = 'en'; // 实际语言在取到后端配置后设置
  const reported = new Set();

  /**
   * 随包字体（fonts/fonts.css）按 unicode-range 分片，用到哪些字才读哪些分片。界面文字第一次出现时
   * 才读会让文字晚一点换字体、重新排版；所以换语言时就在后台把这种语言文案用到的分片先读好（不等待）。
   */
  function preloadFonts() {
    if (!document.fonts || !document.fonts.load) return;
    const table = (window.LOCALES && window.LOCALES[current]) || {};
    const chars = [...new Set(Object.values(table).join(''))].join('');
    for (const face of ['400 13px "Albert Sans"', '600 13px "Albert Sans"', '400 13px "Noto Sans SC"']) {
      document.fonts.load(face, chars).catch(() => {});
    }
  }

  window.T = function (key, params) {
    const table = (window.LOCALES && window.LOCALES[current]) || {};
    // 单复数：数量参数（count 或 n）为 1 且有 `<键>.one` 时用它（英文 "1 item"；中文两份写一样）。
    const one = params && [params.count, params.n].some((v) => v !== undefined && v !== null && Number(v) === 1);
    const template = one && table[`${key}.one`] !== undefined ? table[`${key}.one`] : table[key];
    if (template === undefined) {
      if (!reported.has(key)) {
        reported.add(key);
        console.warn(`missing i18n key: ${key} (${current})`);
      }
      return key;
    }
    return template.replace(/\{([A-Za-z0-9_]+)\}/g,
      (whole, name) => (params && name in params ? String(params[name]) : whole));
  };

  window.I18N = {
    setLanguage(code) {
      current = code === 'zh' ? 'zh' : 'en';
      document.documentElement.lang = current === 'zh' ? 'zh-CN' : 'en';
      document.title = window.T('app.title');
      preloadFonts();
    },
    language: () => current,
    /** 给静态页面上标了 data-i18n（正文）/ data-i18n-label（无障碍名称和提示）/
     *  data-i18n-placeholder 的元素填字。设置语言后调用。 */
    apply(root = document) {
      for (const node of root.querySelectorAll('[data-i18n]')) node.textContent = window.T(node.dataset.i18n);
      for (const node of root.querySelectorAll('[data-i18n-label]')) {
        const text = window.T(node.dataset.i18nLabel);
        node.setAttribute('aria-label', text);
        node.title = text;
      }
      for (const node of root.querySelectorAll('[data-i18n-placeholder]')) {
        node.placeholder = window.T(node.dataset.i18nPlaceholder);
      }
    },
  };
})();
