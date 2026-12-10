# Theme reference

[Back to theme authoring](themes.md)

Omitted settings inherit from the parent. Quote dotted keys in TOML, for example
`"speed.trace" = "#45d9ba"`. Place layout and control values under their own tables.

## Layout

| Key in `[layout]` | Values | Effect |
|---|---|---|
| `dialogs` | `"idm"`, `"modern"` | Task dialog preset and shared dialog typography. |
| `settings` | `"idm"`, `"modern"`, `"follow-dialogs"` | Settings shell. Follows `dialogs` when unset. |
| `settings-forms` | Boolean | Use modern forms inside the modern Settings shell. Defaults to true. |
| `workspace` | `"compact"`, `"spacious"` | Main workspace layout and popup corner treatment. |
| `workspace-accent` | `"none"`, `"fluent"`, `"mac"` | Workspace accent treatment for the toolbar, sidebar and list. |
| `dialog-accents` | Boolean | Accented headers, Settings cards and progress tabs. |
| `selection-marker` | Boolean | Accent marker for the focused selection. |
| `large-egui-text` | Boolean | Use minimum sizes of 12 points for small text, 14 for body and 20 for headings in egui widgets. |
| `flat-popups` | Boolean | Remove egui window and popup shadows. |
| `flat-controls` | Boolean | Use flat field and button surfaces and the solid transfer meter. |
| `borderless-buttons` | Boolean | Draw buttons without decorative outlines. Keep the keyboard focus indicator. |
| `slim-meters` | Boolean | Use slim tracks in shared meter painters. |
| `variable-ui-font` | Boolean | Prefer the system's Segoe UI Variable when present on Windows. |
| `connection-cards` | Boolean | Use a card for the connection map and list. |
| `connection-stripes` | Boolean | Tint alternate connection rows. |
| `speed-panel` | `"off"`, `"summary"`, `"history"` | Status rows, speed and ETA card, or card with the 60-second graph. |
| `compact-progress` | Boolean | Start in compact view when the speed panel is enabled. |

## Control styles

| Key in `[controls]` | Values |
|---|---|
| `button` | `fluent`, `breeze`, `luna`, `aero`, `aqua` |
| `check` | `fluent`, `square`, `adwaita`, `breeze`, `luna`, `aero`, `aqua` |
| `field-focus` | `line`, `border`, `ring` |
| `progress` | `line`, `bar`, `blocks`, `gloss` |
| `scroll` | `overlay`, `classic` |
| `caption` | `system`, `metro`, `adwaita`, `breeze`, `luna`, `aero`, `aqua` |
| `focus` | `dotted`, `ring`, `frame` |

Style values are strings. The caption style applies to title bars SDL can draw on Windows.
The OS controls system title bars.

## Sizes

Put these keys in `[sizes]`. Values are in interface points and accepted from 0 to 400. The
progress panel clamps its plot height, value size and trace width to the visible ranges below.

| Key | Effect |
|---|---|
| `radius` | Corner radius of buttons, text boxes and drop-downs |
| `radius.button` | Corner radius of a glossy push button (Luna, Aero; Aqua's are round at the ends) |
| `radius.part` | Corner radius of a tinted part (an arrow zone, a spin button) |
| `radius.check` | Corner radius of a check box |
| `radius.flyout` | Corner radius of a popup in a window (a calendar, a filter box) |
| `radius.menu-item` | Corner radius of a menu item under the pointer |
| `radius.egui` | Corner radius of egui's own widgets |
| `radius.popup` | Corner radius of tooltips |
| `speed.radius` | Corner radius of the speed panel |
| `speed.plot-radius` | Corner radius of the speed plot |
| `speed.plot-height` | Height of the speed plot (24 to 160 points) |
| `progress.transfer-height` | Download progress track height in points with `slim-meters` enabled. The available space caps the height. |
| `speed.value-size` | Font size for full-view speed and ETA (12 to 30 points) |
| `speed.trace-width` | Speed trace line width (0.5 to 6 points) |
| `dialogs.header-radius` | Modern dialog header corner radius |
| `dialogs.icon-radius` | Modern dialog icon tile corner radius |
| `dialogs.panel-radius` | Modern dialog content card corner radius |
| `connections.radius` | Connection details card corner radius |
| `border` | Width of a control's border |
| `focus-line` | Height of a focused text box's accent line |
| `chevron.width` | Stroke width of a drop-down's chevron |
| `font.dialog` | Dialog text (Tahoma in IDM's dialogs) |
| `font.dialog.bold` | Options pages' titles |
| `font.title` | A window's headline (Tahoma Bold): the browser extension's, the helpers' |
| `font.code` | A sign-in code to type at a service's page |
| `font.ui` | Menus and the main window's text (Segoe UI) |
| `font.ui.bold` | Bold headings in the main window |
| `font.small` | egui's small text |
| `font.body` | egui's body text: tooltips, multi-line boxes |
| `font.heading` | egui's headings |
| `list.row` | Height of a row in the download list |
| `list.header` | Height of the download list's column headers |
| `tooltip.width` | Where a tooltip's text wraps |
| `tooltip.margin-x` | A tooltip's left and right padding |
| `tooltip.margin-top` | A tooltip's top padding |
| `tooltip.margin-bottom` | A tooltip's bottom padding |

## Colour roles

Use `[colors]` for both palettes and `[light]` or `[dark]` for per-mode overrides. Use
`#rrggbb` or `#rrggbbaa` for hexadecimal colours. With a seed table, SDL derives a new
palette for the affected mode. Explicit component colours inherit and the child file can
override them.

| Component key | Effect |
|---|---|
| `speed.panel` | Full-view speed card background. |
| `speed.border` | Speed card outline. |
| `speed.plot` | Speed chart background. |
| `speed.grid` | Speed chart grid lines. |
| `speed.trace` | Speed chart line and points. |
| `speed.text` | Speed and ETA figures and chart title. |
| `speed.muted` | Speed and ETA labels, peak and time captions. |
| `dialogs.header` | Modern task dialog header surface. |
| `dialogs.icon` | Modern dialog icon tile. |
| `dialogs.body` | Modern dialog content and download status surfaces. |
| `dialogs.accent` | Modern dialog header accent when enabled. |
| `connections.panel` | Connection details card background. |
| `connections.border` | Connection details card outline. |
| `connections.stripe` | Alternating connection rows when enabled. |
| `progress.status-accent` | Active download status tab marker. |
| `progress.limiter-accent` | Active limiter tab marker. |
| `progress.completion-accent` | Active completion tab marker. |

The segment colours `"segments.missing"`, `"segments.done"` and `"segments.start"` take one
colour or 13 colours ordered from top to bottom. The `dark`, `focus-line-straight`,
`access-keys-always` and `tree-chevrons` keys take Boolean values.

| Shared role | Effect |
|---|---|
| `window` | Windows' and dialogs' background |
| `text` | Text and glyphs |
| `text.disabled` | Disabled text, the one grey of every greyed control and label |
| `text.muted` | Secondary text: notes, sizes, versions |
| `link` | Text that opens something |
| `error` | Error text |
| `error.strong` | A failed check's message in Options (connection, browser and helper tests) |
| `warning` | Warning text |
| `success` | Success text (a matching checksum) |
| `reach.near` | A download's server near by its round trip (under 60 ms), in Properties |
| `reach.medium` | A server at a medium round trip (60 to 150 ms) |
| `reach.far` | A server far by its round trip (over 150 ms) |
| `flag.edge` | The thin edge around a country's flag |
| `accent` | The accent: focus lines, open and default controls, filters, links' focus |
| `focus.ring` | The dotted keyboard focus rectangle |
| `selection` | A selection's fill: rows, a chosen day, selected text |
| `selection.text` | Text on the selection |
| `selection.muted` | Secondary text on the selection |
| `selection.inactive` | A selected row in a list without the focus |
| `selection.focus` | The focused row's dotted outline on a selected row |
| `group.line` | A group box's frame |
| `etch.shadow` | An etched separator's shadow line |
| `etch.light` | An etched separator's highlight line |
| `tab.page` | A tab page's body |
| `tab` | An unselected tab, and the page's shadow |
| `tab.hot` | A tab under the pointer |
| `chevron` | A drop-down's or spin box's arrow |
| `chevron.disabled` | A greyed arrow |
| `subtle.hot` | A part with no face of its own (an arrow, a column header) under the pointer |
| `subtle.pressed` | Such a part pressed or open |
| `highlight.hot` | A calendar's day or arrow under the pointer, a drop target |
| `highlight.pressed` | A calendar's day or arrow pressed |
| `field` | A text box's or a list's inside |
| `field.border` | A text box's border |
| `field.bottom` | A text box's bottom line while it can be typed in |
| `field.disabled` | A greyed text box's inside |
| `field.disabled.border` | A greyed text box's border |
| `field.readonly` | A read-only text box's inside |
| `field.readonly.border` | A read-only text box's border |
| `combo.chevron` | A drop-down's chevron |
| `combo.arrow.hot` | An editable drop-down's arrow zone under the pointer |
| `combo.arrow.pressed` | An editable drop-down's arrow zone pressed or open |
| `button` | A button's face |
| `button.hot` | A button's face under the pointer |
| `button.pressed` | A button's face pressed |
| `button.border` | A button's border |
| `button.bottom` | A button's bottom edge |
| `button.text` | A button's text |
| `button.text.pressed` | A button's text pressed |
| `button.default.border` | The default button's border |
| `button.default.bottom` | The default button's bottom edge |
| `button.disabled` | A greyed button's face |
| `button.disabled.border` | A greyed button's border |
| `button.accent` | An accent button's face |
| `button.accent.hot` | An accent button's face under the pointer |
| `button.accent.pressed` | An accent button's face pressed |
| `button.accent.bottom` | An accent button's bottom edge |
| `button.accent.text` | An accent button's text |
| `button.accent.text.pressed` | An accent button's text pressed |
| `button.glow` | The glow inside a button under the pointer, where the style draws one (Luna; transparent: none) |
| `gloss` | The shine glossy parts blend toward at their top: buttons, boxes, bars and title bars (Luna, Aero, Aqua) |
| `check` | An unchecked box's or radio's inside |
| `check.hot` | Its inside under the pointer |
| `check.pressed` | Its inside pressed |
| `check.border` | An unchecked box's or radio's border |
| `check.border.hot` | Its border under the pointer |
| `check.border.pressed` | Its border pressed |
| `check.border.disabled` | A greyed unchecked box's border |
| `check.on` | A checked box's or radio's accent |
| `check.on.hot` | The checked accent under the pointer |
| `check.on.pressed` | The checked accent pressed |
| `check.on.disabled` | A greyed checked box's fill |
| `check.mark` | The tick or dot on the checked accent |
| `progress.track` | A progress bar's track |
| `progress.bar` | A progress bar's fill |
| `meter.track` | A meter's track (a download's part done) |
| `meter.edge` | A meter's edge |
| `meter.fill` | A meter's fill |
| `list` | The download list's background |
| `list.frame` | A list's, a table's or a box's outline |
| `grid` | Grid lines between a list's rows in dialogs |
| `list.grid` | The download list's grid lines |
| `header` | Every list's and table's column headers |
| `header.line` | A header's bottom line in dialogs' lists |
| `header.sep` | The dividers between column headers |
| `table.line` | The dividers in the link grabber's and Add torrent's tables |
| `header.sorted` | The sorted column's header |
| `header.sort-arrow` | The sort chevron |
| `row.pressed` | A list row pressed |
| `chip.web` | The download list's Web chip |
| `chip.torrent` | The download list's Torrent chip |
| `chip.text` | Text on a chip |
| `list.drag-ghost` | A column header being dragged |
| `list.marquee` | The rubber band that selects rows |
| `list.marquee.border` | The rubber band's edge |
| `scroll.track` | A scroll bar's track |
| `scroll.corner` | Where two scroll bars meet |
| `scroll.thumb` | A scroll bar's thumb and arrows |
| `scroll.thumb.hot` | The thumb or an arrow under the pointer |
| `scroll.thumb.pressed` | The thumb or an arrow pressed or dragged |
| `menubar` | The menu bar |
| `menubar.bottom` | The menu bar's last row |
| `menubar.line` | The line under the menu bar |
| `menubar.hot` | A menu title under the pointer |
| `menubar.open` | The open menu's title |
| `menu` | A menu's background |
| `menu.item` | A menu item |
| `menu.hot` | A menu item under the pointer |
| `menu.border` | A menu's and a popup's frame |
| `menu.sep` | A menu's separators |
| `menu.text` | A menu's text |
| `menu.glyph` | Bullets, ticks and submenu arrows |
| `menu.text.disabled` | A greyed menu item |
| `toolbar.line` | The toolbar's top line |
| `toolbar.line.light` | The highlight under it |
| `toolbar.hot` | A toolbar button under the pointer |
| `toolbar.hot.faint` | A split button's other part while one is under the pointer |
| `toolbar.pressed` | A toolbar button pressed |
| `toolbar.hot.edge` | A hot toolbar button's edge |
| `toolbar.hot.border` | A hot toolbar button's border (transparent: none) |
| `toolbar.split.shadow` | A split button's divider at rest: its shadow |
| `toolbar.split.light` | The divider's highlight |
| `toolbar.text.disabled` | A greyed toolbar label |
| `toolbar.arrow` | A drop-down button's arrow |
| `icon.disabled` | A greyed icon's ink (its start) |
| `icon.disabled.end` | A greyed icon's ink (its end) |
| `tree` | The categories tree's background |
| `tree.lines` | The tree's dotted connectors |
| `tree.expander` | The tree's chevrons, where the variant draws them |
| `tree.frame` | The categories pane's frame |
| `progress.status` | The progress window's Status value |
| `progress.label.disabled` | A greyed label in the progress window |
| `segments.border` | The segment bar's frame |
| `segments.corner` | The segment bar's corner pixels |
| `pieces.have` | A torrent piece that is here |
| `pieces.partial` | A square standing for pieces partly here |
| `pieces.missing` | A piece not here yet |
| `caption` | A title bar SDL draws itself |
| `caption.text` | Its title and glyphs |
| `caption.text.inactive` | Its title and glyphs while the window isn't the active one, and a greyed button's |
| `caption.hot` | A caption button under the pointer (a tint over the bar) |
| `caption.pressed` | A caption button pressed (a tint over the bar) |
| `caption.button` | A caption button at rest, where the style shows one (a tint over the bar; transparent: none) |
| `caption.close` | Close under the pointer |
| `caption.close.text` | Close's glyph under the pointer |
| `caption.inactive` | A title bar SDL draws, while its window isn't the active one (transparent: as when active) |
| `drop-target.edge` | The drop target's edge at rest |
| `egui.panel` | egui's panel background |
| `egui.window` | Tooltips' background |
| `egui.window.border` | Tooltips' border |
| `egui.text` | Tooltips' text |
| `egui.selection.text` | Selected text's ink in egui's boxes |
| `egui.extreme` | egui's darkest (or lightest) background |
| `egui.faint` | egui's faint background |
| `egui.widget` | egui's widgets at rest |
| `egui.widget.border` | Their border (transparent: none) |
