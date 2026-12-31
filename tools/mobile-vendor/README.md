# 手机 Web 组件

手机端由原生 ES 模块组成。日常构建直接使用仓库内的 `src/ui/remote-mobile/vendor.js`，电脑端和中继均从同源提供该文件。只有升级组件才需要运行 npm。

| 上游 | 入口 | 行为 |
| --- | --- | --- |
| [Floating UI DOM](https://floating-ui.com/docs/computePosition) | `viewport.js` | 「更多」跟随工具栏。菜单打开时用 autoUpdate、offset、flip、shift 定位，关闭时移除监听。 |
| [Embla Carousel](https://github.com/davidjerleke/embla-carousel/tree/v8.6.0) | `shortcuts.js` | Fn 快捷键溢出时启动横向拖动与吸附，收起后释放实例。 |
| [jsQR](../../src/ui/vendor/jsQR.js) | `surface.js` | 浏览器缺少原生二维码识别能力时，在本机识别相机画面。构建时复用仓库内的源码和 [Apache 2.0 许可](../../src/ui/vendor/jsQR.LICENSE)。 |
| [NumberFlow](https://number-flow.barvian.me/vanilla) | `control.js`、`files.js` | 低额度提示、当前文件进度。切换账号、文件时重置数字，遵循系统减少动态效果偏好。 |

长按反馈参考 [Scrolltide Decant](https://www.scrolltide.co/components/decant) 的进度提示思路，窗口入口与浮层参考 [Traced](https://www.navbar.gallery/navbar/traced) 的收展层次。两处视觉实现使用项目自己的图标、颜色和交互状态。

## 升级与验证

在本目录核对上游版本、许可证和 API 后修改依赖及锁文件。Embla 8.6.0 的 npm 包未附授权文件，随仓保留[对应标签的原文](https://github.com/davidjerleke/embla-carousel/blob/v8.6.0/LICENSE)。生成器把实际依赖的授权声明写入产物。

```sh
npm ci --ignore-scripts --no-fund --no-audit
npm run build
npm run check
```

回到项目根目录同步资源并运行浏览器测试。Chrome 使用合成窗口、文件和语音事件。

```sh
python -B -X utf8 tools/sync_mobile_assets.py
python -B -X utf8 tools/build_explorer.py
python -B -X utf8 tools/sync_mobile_assets.py --check
python -B -X utf8 tests/ui_remote_mobile_phase4.py
python -B -X utf8 tests/ui_remote_shortcut_rail.py
python -B -X utf8 tests/ui_remote_pair.py
```
