extends Control
## 全局严格单调 Z-Index 模态弹窗系统
## Z-Index 契约: ModalRoot(60) < CGFullViewer(75) < ConfirmDialog(85) < ToastNotify(100)
## 全弹窗高不透明度纯代码自绘，严禁在中文确认框/设置页背后叠贴原版日文图造成叠字重影。

const I18n = preload("res://scripts/i18n.gd")
const AssetCache = preload("res://scripts/asset_cache.gd")

signal modal_opened
signal modal_closed
signal request_save_slot(slot: int)
signal request_load_slot(slot: int)
signal request_play_voice(voice_name: String)
signal request_start_reco(scr_name: String)
signal request_play_bgm(bgm_file: String)
signal request_stop_bgm
signal request_config_changed(cfg: Dictionary)
signal request_language_changed(lang: String)
signal request_unlock_all

var engine: Object
var cache: AssetCache
var lang: String = "zh"
var is_recollection: bool = false

# 顶层 Z-Index 分层容器
var modal_root: Control
var modal_backdrop: ColorRect
var modal_panel: PanelContainer
var modal_title_lbl: Label
var modal_close_btn: Button
var modal_body: Control

var cg_viewer: Control
var cg_viewer_tex: TextureRect
var cg_viewer_hint: Label
var cg_viewer_count: Label
var cg_viewer_back_btn: Button
var _cg_group_files: Array[String] = []
var _cg_group_idx: int = 0
var _cg_zoom: float = 1.0
var _cg_pan: Vector2 = Vector2.ZERO
var _cg_tex_cache: ImageTexture = null
var _cg_touch_pts: Dictionary = {}
var _cg_pinch_dist: float = 0.0
var _cg_tap_start_pos: Vector2 = Vector2.ZERO
var _cg_dragged: bool = false

var confirm_root: Control
var confirm_msg_lbl: Label
var confirm_yes_btn: Button
var confirm_no_btn: Button
var _confirm_callback: Callable

var toast_panel: PanelContainer
var toast_lbl: Label
var _toast_timer: float = 0.0

var active_modal: String = "" # "", "save", "load", "backlog", "config", "gallery", "event", "music", "help"
var last_closed_modal: String = ""
var _save_page: int = 0
var _cfg_tab: int = 0
var _gallery_tab: int = 0
var _event_tab: int = 0
var _music_playing_file: String = ""

func setup(p_engine: Object, p_cache: AssetCache) -> void:
	engine = p_engine
	cache = p_cache
	position = Vector2.ZERO
	size = Vector2(800, 600)
	mouse_filter = Control.MOUSE_FILTER_IGNORE

	_build_modal_shell()
	_build_cg_viewer()
	_build_confirm_dialog()
	_build_toast()

func is_any_open() -> bool:
	return not active_modal.is_empty() or cg_viewer.visible or confirm_root.visible

func set_language(p_lang: String) -> void:
	lang = p_lang
	# 切换语言时清除旧语种 Toast 防止中/日混显
	if toast_panel != null:
		toast_panel.visible = false
		_toast_timer = 0.0
	if confirm_root.visible:
		confirm_yes_btn.text = I18n.tr_key(lang, "confirm_yes")
		confirm_no_btn.text = I18n.tr_key(lang, "confirm_no")
	if cg_viewer.visible:
		cg_viewer_hint.text = I18n.tr_key(lang, "cg_viewer_hint")
		cg_viewer_back_btn.text = I18n.tr_key(lang, "close_btn")
	if not active_modal.is_empty():
		_refresh_active_modal()

## 统一页签 / 分页 / 语种按钮激活高亮样式（修复 disabled 态字体变灰变暗问题）
func _apply_tab_style(btn: Button, active: bool) -> void:
	btn.disabled = active
	if active:
		var sb := _style_box(Color(0.54, 0.22, 0.40, 1.0), Color(1.0, 0.80, 0.88, 1.0), 6, 2)
		sb.content_margin_left = 6
		sb.content_margin_right = 6
		sb.content_margin_top = 4
		sb.content_margin_bottom = 4
		btn.add_theme_stylebox_override("disabled", sb)
		btn.add_theme_stylebox_override("normal", sb)
		btn.add_theme_color_override("font_disabled_color", Color(1.0, 0.98, 1.0, 1.0))
		btn.add_theme_color_override("font_color", Color(1.0, 0.98, 1.0, 1.0))
	else:
		var sb := _style_box(Color(0.18, 0.13, 0.22, 0.95), Color(0.52, 0.38, 0.48, 0.85), 6, 1)
		sb.content_margin_left = 6
		sb.content_margin_right = 6
		sb.content_margin_top = 4
		sb.content_margin_bottom = 4
		var sbh := _style_box(Color(0.28, 0.18, 0.32, 0.98), Color(0.84, 0.62, 0.74, 0.95), 6, 1)
		sbh.content_margin_left = 6
		sbh.content_margin_right = 6
		sbh.content_margin_top = 4
		sbh.content_margin_bottom = 4
		btn.add_theme_stylebox_override("normal", sb)
		btn.add_theme_stylebox_override("hover", sbh)
		btn.add_theme_color_override("font_color", Color(0.86, 0.82, 0.88, 1.0))
		btn.add_theme_color_override("font_hover_color", Color(1.0, 0.96, 0.99, 1.0))

## 将内部回想脚本名转为友好中/日展示名，防止裸露内部脚本 ID
func _format_reco_title(scr_name: String) -> String:
	if lang != "zh":
		return scr_name
	var s := scr_name
	# 去掉开头的两位数字编号前缀（如 01_ / 05_）
	if s.length() > 3 and s[2] == "_":
		s = s.substr(3)
	var reps := [
		["リディア", "莉迪亚"],
		["ヒルダ", "希尔达"],
		["エレノア", "艾蕾诺亚"],
		["ノーラ", "诺拉"],
		["共通", "共通"],
		["ハーレム", "后宫"],
		["ハッピー", "幸福结局"],
		["バッド", "坏结局"],
		["調教後", "调教后"],
		["調教", "调教"],
		["お披露目", "初夜披露"],
		["一日の終わり", "日终"],
		["選択前", "选择前"],
		["選択", "选择"],
		["２章", "2章"],
		["３章", "3章"],
		["４章", "4章"],
		["５章", "5章"],
		["ＯＰ", "序章"],
		["_", "·"],
	]
	for pair in reps:
		s = s.replace(pair[0], pair[1])
	return s

func _style_box(bg: Color, border: Color = Color(0.55, 0.42, 0.48, 0.9), radius: int = 6, bw: int = 2) -> StyleBoxFlat:
	var sb := StyleBoxFlat.new()
	sb.bg_color = bg
	sb.border_color = border
	sb.set_border_width_all(bw)
	sb.set_corner_radius_all(radius)
	sb.content_margin_left = 12
	sb.content_margin_right = 12
	sb.content_margin_top = 8
	sb.content_margin_bottom = 8
	return sb

func _style_action_btn(btn: Button, primary: bool = false) -> void:
	btn.focus_mode = Control.FOCUS_NONE
	var n_bg := Color(0.46, 0.20, 0.36, 0.98) if primary else Color(0.18, 0.13, 0.24, 0.96)
	var n_bd := Color(0.95, 0.72, 0.84, 1.0) if primary else Color(0.64, 0.48, 0.58, 0.92)
	var h_bg := Color(0.58, 0.26, 0.45, 1.0) if primary else Color(0.30, 0.20, 0.36, 0.98)
	var d_bg := Color(0.11, 0.08, 0.14, 0.72)
	var d_bd := Color(0.34, 0.26, 0.34, 0.65)
	var sbn := _style_box(n_bg, n_bd, 6, 1)
	sbn.content_margin_left = 10; sbn.content_margin_right = 10; sbn.content_margin_top = 4; sbn.content_margin_bottom = 4
	var sbh := _style_box(h_bg, Color(1.0, 0.82, 0.90, 1.0), 6, 2)
	sbh.content_margin_left = 10; sbh.content_margin_right = 10; sbh.content_margin_top = 4; sbh.content_margin_bottom = 4
	var sbd := _style_box(d_bg, d_bd, 6, 1)
	sbd.content_margin_left = 10; sbd.content_margin_right = 10; sbd.content_margin_top = 4; sbd.content_margin_bottom = 4
	btn.add_theme_stylebox_override("normal", sbn)
	btn.add_theme_stylebox_override("hover", sbh)
	btn.add_theme_stylebox_override("pressed", sbh)
	btn.add_theme_stylebox_override("disabled", sbd)
	btn.add_theme_color_override("font_color", Color(0.98, 0.95, 0.98, 1.0))
	btn.add_theme_color_override("font_hover_color", Color(1.0, 1.0, 1.0, 1.0))
	btn.add_theme_color_override("font_disabled_color", Color(0.62, 0.56, 0.64, 0.92))

func _style_checkbox(cb: CheckBox) -> void:
	cb.focus_mode = Control.FOCUS_NONE
	var nsb := _style_box(Color(0.15, 0.11, 0.20, 0.92), Color(0.54, 0.42, 0.54, 0.85), 5, 1)
	nsb.content_margin_left = 10; nsb.content_margin_right = 10; nsb.content_margin_top = 4; nsb.content_margin_bottom = 4
	var hsb := _style_box(Color(0.24, 0.16, 0.30, 0.96), Color(0.86, 0.66, 0.78, 0.96), 5, 1)
	hsb.content_margin_left = 10; hsb.content_margin_right = 10; hsb.content_margin_top = 4; hsb.content_margin_bottom = 4
	cb.add_theme_stylebox_override("normal", nsb)
	cb.add_theme_stylebox_override("hover", hsb)
	cb.add_theme_stylebox_override("pressed", hsb)
	cb.add_theme_stylebox_override("hover_pressed", hsb)
	cb.add_theme_color_override("font_color", Color(0.95, 0.92, 0.97, 1.0))
	cb.add_theme_color_override("font_pressed_color", Color(1.0, 0.88, 0.94, 1.0))
	cb.add_theme_color_override("font_hover_color", Color(1.0, 0.98, 1.0, 1.0))

func _hide_toast() -> void:
	if toast_panel != null:
		toast_panel.visible = false
		_toast_timer = 0.0

func _build_modal_shell() -> void:
	modal_root = Control.new()
	modal_root.position = Vector2.ZERO
	modal_root.size = Vector2(800, 600)
	modal_root.z_index = 60
	modal_root.visible = false
	modal_root.mouse_filter = Control.MOUSE_FILTER_STOP
	add_child(modal_root)

	modal_backdrop = ColorRect.new()
	modal_backdrop.position = Vector2.ZERO
	modal_backdrop.size = Vector2(800, 600)
	modal_backdrop.color = Color(0.03, 0.02, 0.05, 0.96)
	modal_backdrop.mouse_filter = Control.MOUSE_FILTER_STOP
	modal_root.add_child(modal_backdrop)

	modal_panel = PanelContainer.new()
	modal_panel.position = Vector2(28, 22)
	modal_panel.size = Vector2(744, 556)
	modal_panel.add_theme_stylebox_override("panel", _style_box(Color(0.11, 0.08, 0.13, 0.97), Color(0.68, 0.48, 0.56, 1.0), 8, 2))
	modal_root.add_child(modal_panel)

	var vbox := VBoxContainer.new()
	vbox.size_flags_horizontal = Control.SIZE_EXPAND_FILL
	vbox.size_flags_vertical = Control.SIZE_EXPAND_FILL
	vbox.add_theme_constant_override("separation", 8)
	modal_panel.add_child(vbox)

	# 顶部标题栏
	var header := HBoxContainer.new()
	header.custom_minimum_size = Vector2(0, 42)
	vbox.add_child(header)

	modal_title_lbl = Label.new()
	modal_title_lbl.size_flags_horizontal = Control.SIZE_EXPAND_FILL
	modal_title_lbl.add_theme_font_size_override("font_size", 22)
	modal_title_lbl.add_theme_color_override("font_color", Color(0.98, 0.88, 0.92))
	header.add_child(modal_title_lbl)

	modal_close_btn = Button.new()
	modal_close_btn.custom_minimum_size = Vector2(96, 40)
	modal_close_btn.add_theme_font_size_override("font_size", 17)
	_style_action_btn(modal_close_btn, false)
	modal_close_btn.pressed.connect(close_all)
	header.add_child(modal_close_btn)

	var sep := HSeparator.new()
	vbox.add_child(sep)

	modal_body = Control.new()
	modal_body.size_flags_horizontal = Control.SIZE_EXPAND_FILL
	modal_body.size_flags_vertical = Control.SIZE_EXPAND_FILL
	modal_body.custom_minimum_size = Vector2(700, 470)
	vbox.add_child(modal_body)

func _build_cg_viewer() -> void:
	cg_viewer = Control.new()
	cg_viewer.position = Vector2.ZERO
	cg_viewer.size = Vector2(800, 600)
	cg_viewer.z_index = 75
	cg_viewer.visible = false
	cg_viewer.clip_contents = true
	cg_viewer.mouse_filter = Control.MOUSE_FILTER_STOP
	cg_viewer.gui_input.connect(_on_cg_viewer_input)
	add_child(cg_viewer)

	var bg := ColorRect.new()
	bg.size = Vector2(800, 600)
	bg.color = Color(0, 0, 0, 1)
	bg.mouse_filter = Control.MOUSE_FILTER_IGNORE
	cg_viewer.add_child(bg)

	cg_viewer_tex = TextureRect.new()
	cg_viewer_tex.position = Vector2.ZERO
	cg_viewer_tex.size = Vector2(800, 600)
	cg_viewer_tex.pivot_offset = Vector2(400, 300)
	cg_viewer_tex.expand_mode = TextureRect.EXPAND_IGNORE_SIZE
	cg_viewer_tex.stretch_mode = TextureRect.STRETCH_KEEP_ASPECT_CENTERED
	cg_viewer_tex.mouse_filter = Control.MOUSE_FILTER_IGNORE
	cg_viewer.add_child(cg_viewer_tex)

	# 控制栏置于底缘，绝不遮挡 CG 上半部人物头脸/皇冠
	var bar := PanelContainer.new()
	bar.position = Vector2(12, 548)
	bar.size = Vector2(776, 42)
	bar.add_theme_stylebox_override("panel", _style_box(Color(0.05, 0.04, 0.07, 0.82), Color(0.68, 0.52, 0.60, 0.75), 6, 1))
	cg_viewer.add_child(bar)

	var hb := HBoxContainer.new()
	bar.add_child(hb)

	cg_viewer_count = Label.new()
	cg_viewer_count.add_theme_font_size_override("font_size", 16)
	cg_viewer_count.custom_minimum_size = Vector2(90, 0)
	hb.add_child(cg_viewer_count)

	cg_viewer_hint = Label.new()
	cg_viewer_hint.size_flags_horizontal = Control.SIZE_EXPAND_FILL
	cg_viewer_hint.add_theme_font_size_override("font_size", 14)
	cg_viewer_hint.add_theme_color_override("font_color", Color(0.92, 0.88, 0.90))
	hb.add_child(cg_viewer_hint)

	cg_viewer_back_btn = Button.new()
	cg_viewer_back_btn.custom_minimum_size = Vector2(88, 32)
	_style_action_btn(cg_viewer_back_btn, false)
	cg_viewer_back_btn.pressed.connect(func():
		cg_viewer.visible = false
	)
	hb.add_child(cg_viewer_back_btn)

func _build_confirm_dialog() -> void:
	confirm_root = Control.new()
	confirm_root.position = Vector2.ZERO
	confirm_root.size = Vector2(800, 600)
	confirm_root.z_index = 85
	confirm_root.visible = false
	confirm_root.mouse_filter = Control.MOUSE_FILTER_STOP
	add_child(confirm_root)

	var dim := ColorRect.new()
	dim.size = Vector2(800, 600)
	dim.color = Color(0.02, 0.01, 0.04, 0.84)
	dim.mouse_filter = Control.MOUSE_FILTER_STOP
	confirm_root.add_child(dim)

	# 纯代码高不透明度确认框（加宽防孤字换行，零透底）
	var panel := PanelContainer.new()
	panel.position = Vector2(140, 195)
	panel.size = Vector2(520, 210)
	panel.add_theme_stylebox_override("panel", _style_box(Color(0.11, 0.07, 0.15, 0.99), Color(0.90, 0.66, 0.76, 1.0), 10, 2))
	confirm_root.add_child(panel)

	var vb := VBoxContainer.new()
	vb.size_flags_horizontal = Control.SIZE_EXPAND_FILL
	vb.size_flags_vertical = Control.SIZE_EXPAND_FILL
	vb.add_theme_constant_override("separation", 18)
	panel.add_child(vb)

	confirm_msg_lbl = Label.new()
	confirm_msg_lbl.size_flags_horizontal = Control.SIZE_EXPAND_FILL
	confirm_msg_lbl.size_flags_vertical = Control.SIZE_EXPAND_FILL
	confirm_msg_lbl.horizontal_alignment = HORIZONTAL_ALIGNMENT_CENTER
	confirm_msg_lbl.vertical_alignment = VERTICAL_ALIGNMENT_CENTER
	confirm_msg_lbl.autowrap_mode = TextServer.AUTOWRAP_WORD_SMART
	confirm_msg_lbl.add_theme_font_size_override("font_size", 17)
	confirm_msg_lbl.add_theme_color_override("font_color", Color(0.98, 0.95, 0.97))
	vb.add_child(confirm_msg_lbl)

	var hb := HBoxContainer.new()
	hb.alignment = BoxContainer.ALIGNMENT_CENTER
	hb.add_theme_constant_override("separation", 36)
	vb.add_child(hb)

	confirm_yes_btn = Button.new()
	confirm_yes_btn.custom_minimum_size = Vector2(144, 46)
	confirm_yes_btn.add_theme_font_size_override("font_size", 17)
	_style_action_btn(confirm_yes_btn, true)
	confirm_yes_btn.pressed.connect(func():
		confirm_root.visible = false
		if _confirm_callback.is_valid():
			var cb := _confirm_callback
			_confirm_callback = Callable()
			cb.call()
	)
	hb.add_child(confirm_yes_btn)

	confirm_no_btn = Button.new()
	confirm_no_btn.custom_minimum_size = Vector2(144, 46)
	confirm_no_btn.add_theme_font_size_override("font_size", 17)
	_style_action_btn(confirm_no_btn, false)
	confirm_no_btn.pressed.connect(func():
		confirm_root.visible = false
		_confirm_callback = Callable()
	)
	hb.add_child(confirm_no_btn)

func _build_toast() -> void:
	toast_panel = PanelContainer.new()
	# 动态停靠顶部安全居中区，绝不遮挡底栏 6 钮或弹窗底部列表项
	toast_panel.position = Vector2(210, 14)
	toast_panel.size = Vector2(380, 38)
	toast_panel.z_index = 100
	toast_panel.visible = false
	toast_panel.mouse_filter = Control.MOUSE_FILTER_IGNORE
	var tsb := _style_box(Color(0.16, 0.08, 0.20, 0.98), Color(0.94, 0.72, 0.84, 1.0), 18, 2)
	tsb.content_margin_top = 4; tsb.content_margin_bottom = 4
	toast_panel.add_theme_stylebox_override("panel", tsb)
	add_child(toast_panel)

	toast_lbl = Label.new()
	toast_lbl.horizontal_alignment = HORIZONTAL_ALIGNMENT_CENTER
	toast_lbl.vertical_alignment = VERTICAL_ALIGNMENT_CENTER
	toast_lbl.add_theme_font_size_override("font_size", 15)
	toast_lbl.add_theme_color_override("font_color", Color(1.0, 0.96, 0.98))
	toast_lbl.mouse_filter = Control.MOUSE_FILTER_IGNORE
	toast_panel.add_child(toast_lbl)

func show_toast(msg: String, sec: float = 1.6) -> void:
	toast_lbl.text = msg
	if not active_modal.is_empty():
		toast_panel.position = Vector2(250, 26)
		toast_panel.size = Vector2(360, 38)
	else:
		toast_panel.position = Vector2(210, 14)
		toast_panel.size = Vector2(380, 38)
	toast_panel.visible = true
	_toast_timer = sec

func show_confirm(msg: String, on_yes: Callable) -> void:
	confirm_msg_lbl.text = msg
	confirm_yes_btn.text = I18n.tr_key(lang, "confirm_yes")
	confirm_no_btn.text = I18n.tr_key(lang, "confirm_no")
	_confirm_callback = on_yes
	confirm_root.visible = true

func close_top_or_all() -> bool:
	if confirm_root.visible:
		confirm_root.visible = false
		_confirm_callback = Callable()
		return true
	if cg_viewer.visible:
		cg_viewer.visible = false
		return true
	if not active_modal.is_empty():
		close_all()
		return true
	return false

func close_all() -> void:
	var was_open := not active_modal.is_empty()
	if was_open:
		last_closed_modal = active_modal
	active_modal = ""
	modal_root.visible = false
	cg_viewer.visible = false
	confirm_root.visible = false
	_hide_toast()
	_clear_body()
	if was_open:
		modal_closed.emit()

func open_modal(kind: String) -> void:
	if kind == "save" and is_recollection:
		show_toast(I18n.tr_key(lang, "toast_reco_no_save"))
		return
	var was_closed := active_modal.is_empty()
	if active_modal != kind:
		_hide_toast()
	active_modal = kind
	modal_root.visible = true
	_refresh_active_modal()
	if was_closed:
		modal_opened.emit()

func _clear_body() -> void:
	for c in modal_body.get_children():
		modal_body.remove_child(c)
		c.queue_free()

func _refresh_active_modal() -> void:
	_clear_body()
	modal_close_btn.text = I18n.tr_key(lang, "close_btn")
	match active_modal:
		"save":
			modal_title_lbl.text = I18n.tr_key(lang, "save_title")
			_build_saveload_body(true)
		"load":
			modal_title_lbl.text = I18n.tr_key(lang, "load_title")
			_build_saveload_body(false)
		"backlog":
			modal_title_lbl.text = I18n.tr_key(lang, "backlog_title")
			_build_backlog_body()
		"config":
			modal_title_lbl.text = I18n.tr_key(lang, "config_title")
			_build_config_body()
		"gallery":
			modal_title_lbl.text = I18n.tr_key(lang, "gallery_title")
			_build_gallery_body()
		"event":
			modal_title_lbl.text = I18n.tr_key(lang, "event_title")
			_build_event_body()
		"music":
			modal_title_lbl.text = I18n.tr_key(lang, "music_title")
			_build_music_body()
		"help":
			modal_title_lbl.text = I18n.tr_key(lang, "help_title")
			_build_help_body()

# ============================================================================
# 1. 存读档界面（10 页 × 10 槽 = 100 槽，离屏纯净缩略图 + 本地时间 + 双语预览）
# ============================================================================
func _build_saveload_body(is_save: bool) -> void:
	var vb := VBoxContainer.new()
	vb.set_anchors_preset(Control.PRESET_FULL_RECT)
	vb.add_theme_constant_override("separation", 8)
	modal_body.add_child(vb)

	# 10 页分页栏
	var pages_hb := HBoxContainer.new()
	pages_hb.add_theme_constant_override("separation", 6)
	vb.add_child(pages_hb)
	for p in 10:
		var pb := Button.new()
		pb.text = "P%02d" % (p + 1)
		pb.custom_minimum_size = Vector2(64, 38)
		_apply_tab_style(pb, p == _save_page)
		pb.pressed.connect(func():
			_save_page = p
			_refresh_active_modal()
		)
		pages_hb.add_child(pb)

	# 2 列 × 5 行 = 10 槽
	var grid := GridContainer.new()
	grid.columns = 2
	grid.size_flags_horizontal = Control.SIZE_EXPAND_FILL
	grid.size_flags_vertical = Control.SIZE_EXPAND_FILL
	grid.add_theme_constant_override("h_separation", 10)
	grid.add_theme_constant_override("v_separation", 8)
	vb.add_child(grid)

	var slots_raw = JSON.parse_string(engine.list_save_slots_json(_save_page))
	var slots: Array = slots_raw if typeof(slots_raw) == TYPE_ARRAY else []

	for s in slots:
		var slot_no: int = int(s.get("slot", 0))
		var exists: bool = bool(s.get("exists", false))
		var card := Button.new()
		card.size_flags_horizontal = Control.SIZE_EXPAND_FILL
		card.size_flags_vertical = Control.SIZE_EXPAND_FILL
		card.custom_minimum_size = Vector2(340, 78)
		card.disabled = (not is_save and not exists)
		_style_action_btn(card, false)

		var hb := HBoxContainer.new()
		hb.set_anchors_preset(Control.PRESET_FULL_RECT)
		hb.offset_left = 8
		hb.offset_right = -8
		hb.offset_top = 6
		hb.offset_bottom = -6
		hb.mouse_filter = Control.MOUSE_FILTER_IGNORE
		hb.add_theme_constant_override("separation", 10)
		card.add_child(hb)

		var thumb := TextureRect.new()
		thumb.custom_minimum_size = Vector2(88, 66)
		thumb.expand_mode = TextureRect.EXPAND_IGNORE_SIZE
		thumb.stretch_mode = TextureRect.STRETCH_KEEP_ASPECT_CENTERED
		thumb.mouse_filter = Control.MOUSE_FILTER_IGNORE
		if exists and s.get("thumb_path", null) != null:
			var tp := str(s.get("thumb_path", ""))
			if FileAccess.file_exists(tp):
				var im := Image.load_from_file(tp)
				if im != null and not im.is_empty():
					thumb.texture = ImageTexture.create_from_image(im)
		hb.add_child(thumb)

		var info_vb := VBoxContainer.new()
		info_vb.size_flags_horizontal = Control.SIZE_EXPAND_FILL
		info_vb.mouse_filter = Control.MOUSE_FILTER_IGNORE
		hb.add_child(info_vb)

		var top_lbl := Label.new()
		top_lbl.mouse_filter = Control.MOUSE_FILTER_IGNORE
		top_lbl.add_theme_font_size_override("font_size", 14)
		top_lbl.add_theme_color_override("font_color", Color(0.95, 0.8, 0.88))
		top_lbl.text = "#%03d  %s" % [slot_no, str(s.get("timestamp", "")) if exists else I18n.tr_key(lang, "empty_slot")]
		info_vb.add_child(top_lbl)

		var prev_lbl := Label.new()
		prev_lbl.mouse_filter = Control.MOUSE_FILTER_IGNORE
		prev_lbl.size_flags_horizontal = Control.SIZE_EXPAND_FILL
		prev_lbl.autowrap_mode = TextServer.AUTOWRAP_WORD_SMART
		prev_lbl.clip_text = true
		prev_lbl.custom_minimum_size = Vector2(210, 38)
		prev_lbl.add_theme_font_size_override("font_size", 13)
		if exists:
			var spk := str(s.get("speaker", ""))
			var txt := str(s.get("preview_text", ""))
			prev_lbl.text = (("【%s】" % spk) if not spk.is_empty() else "") + txt
		info_vb.add_child(prev_lbl)

		card.pressed.connect(func():
			if is_save:
				if exists:
					show_confirm(I18n.tr_key(lang, "confirm_save") % slot_no, func():
						request_save_slot.emit(slot_no)
					)
				else:
					request_save_slot.emit(slot_no)
			else:
				show_confirm(I18n.tr_key(lang, "confirm_load") % slot_no, func():
					request_load_slot.emit(slot_no)
				)
		)
		grid.add_child(card)

# ============================================================================
# 2. 履历界面（严格防 0px 塌缩、滚轮/拖拽滚动、支持点击条目重听语音）
# ============================================================================
func _build_backlog_body() -> void:
	var scroll := ScrollContainer.new()
	scroll.set_anchors_preset(Control.PRESET_FULL_RECT)
	scroll.horizontal_scroll_mode = ScrollContainer.SCROLL_MODE_DISABLED
	scroll.size_flags_horizontal = Control.SIZE_EXPAND_FILL
	scroll.size_flags_vertical = Control.SIZE_EXPAND_FILL
	modal_body.add_child(scroll)

	var list_vb := VBoxContainer.new()
	list_vb.size_flags_horizontal = Control.SIZE_EXPAND_FILL
	list_vb.custom_minimum_size = Vector2(680, 0)
	list_vb.add_theme_constant_override("separation", 8)
	scroll.add_child(list_vb)

	var raw = JSON.parse_string(engine.get_backlog_json())
	var items: Array = raw if typeof(raw) == TYPE_ARRAY else []
	if items.is_empty():
		var empty := Label.new()
		empty.text = I18n.tr_key(lang, "backlog_empty")
		empty.custom_minimum_size = Vector2(680, 60)
		empty.horizontal_alignment = HORIZONTAL_ALIGNMENT_CENTER
		empty.vertical_alignment = VERTICAL_ALIGNMENT_CENTER
		empty.add_theme_font_size_override("font_size", 18)
		list_vb.add_child(empty)
		return

	for entry in items:
		var row_panel := PanelContainer.new()
		row_panel.size_flags_horizontal = Control.SIZE_EXPAND_FILL
		row_panel.add_theme_stylebox_override("panel", _style_box(Color(0.16, 0.12, 0.2, 0.9), Color(0.45, 0.35, 0.45, 0.7), 6, 1))
		list_vb.add_child(row_panel)

		var hb := HBoxContainer.new()
		hb.size_flags_horizontal = Control.SIZE_EXPAND_FILL
		hb.add_theme_constant_override("separation", 10)
		row_panel.add_child(hb)

		var txt_vb := VBoxContainer.new()
		txt_vb.size_flags_horizontal = Control.SIZE_EXPAND_FILL
		hb.add_child(txt_vb)

		var spk := str(entry.get("speaker", ""))
		if not spk.is_empty():
			var spk_lbl := Label.new()
			spk_lbl.text = "【%s】" % spk
			spk_lbl.add_theme_font_size_override("font_size", 15)
			spk_lbl.add_theme_color_override("font_color", Color(1.0, 0.78, 0.86))
			txt_vb.add_child(spk_lbl)

		var body_lbl := Label.new()
		body_lbl.text = str(entry.get("body", "")).strip_edges()
		body_lbl.size_flags_horizontal = Control.SIZE_EXPAND_FILL
		body_lbl.autowrap_mode = TextServer.AUTOWRAP_WORD_SMART
		body_lbl.custom_minimum_size = Vector2(540, 26)
		body_lbl.add_theme_font_size_override("font_size", 16)
		body_lbl.add_theme_color_override("font_color", Color(0.96, 0.94, 0.97))
		txt_vb.add_child(body_lbl)

		var voice_val = entry.get("voice", null)
		if voice_val != null and not str(voice_val).is_empty():
			var v_str := str(voice_val)
			var v_btn := Button.new()
			v_btn.text = I18n.tr_key(lang, "backlog_play")
			v_btn.custom_minimum_size = Vector2(78, 44)
			v_btn.pressed.connect(func():
				request_play_voice.emit(v_str)
			)
			hb.add_child(v_btn)

	# 默认自动滚到底部最新一句
	call_deferred("_scroll_to_bottom", scroll)

func _scroll_to_bottom(scroll: ScrollContainer) -> void:
	if is_instance_valid(scroll):
		var vbar := scroll.get_v_scroll_bar()
		if vbar != null:
			scroll.scroll_vertical = int(vbar.max_value)

# ============================================================================
# 3. 系统设置（1:1 复刻 PC 原版 3 大分类全项 + 双语热切 + 一键解锁全鉴赏）
# ============================================================================
func _build_config_body() -> void:
	var cfg_raw = JSON.parse_string(engine.get_config_json())
	var cfg: Dictionary = cfg_raw if typeof(cfg_raw) == TYPE_DICTIONARY else {}

	var vb := VBoxContainer.new()
	vb.set_anchors_preset(Control.PRESET_FULL_RECT)
	vb.add_theme_constant_override("separation", 10)
	modal_body.add_child(vb)

	# 3 分类 Tab 按钮
	var tab_hb := HBoxContainer.new()
	tab_hb.add_theme_constant_override("separation", 10)
	vb.add_child(tab_hb)
	var tab_keys := ["cfg_tab_sound", "cfg_tab_msg", "cfg_tab_vol"]
	for i in 3:
		var tb := Button.new()
		tb.text = I18n.tr_key(lang, tab_keys[i])
		tb.size_flags_horizontal = Control.SIZE_EXPAND_FILL
		tb.custom_minimum_size = Vector2(0, 42)
		_apply_tab_style(tb, i == _cfg_tab)
		tb.pressed.connect(func():
			_cfg_tab = i
			_refresh_active_modal()
		)
		tab_hb.add_child(tb)

	var scroll := ScrollContainer.new()
	scroll.size_flags_horizontal = Control.SIZE_EXPAND_FILL
	scroll.size_flags_vertical = Control.SIZE_EXPAND_FILL
	vb.add_child(scroll)

	var content := VBoxContainer.new()
	content.size_flags_horizontal = Control.SIZE_EXPAND_FILL
	content.custom_minimum_size = Vector2(680, 0)
	content.add_theme_constant_override("separation", 10)
	scroll.add_child(content)

	var emit_cfg := func():
		request_config_changed.emit(cfg)

	if _cfg_tab == 0:
		# 分类 1：声音与特效（含 6 角色独立语音开关）
		_add_check(content, I18n.tr_key(lang, "cfg_voice_master"), bool(cfg.get("voice_master_on", true)), func(v): cfg["voice_master_on"] = v; emit_cfg.call())
		_add_check(content, I18n.tr_key(lang, "cfg_keep_voice"), bool(cfg.get("keep_voice_on_advance", false)), func(v): cfg["keep_voice_on_advance"] = v; emit_cfg.call())

		var char_lbl := Label.new()
		char_lbl.text = I18n.tr_key(lang, "cfg_char_voices")
		char_lbl.add_theme_font_size_override("font_size", 16)
		char_lbl.add_theme_color_override("font_color", Color(0.95, 0.82, 0.88))
		content.add_child(char_lbl)

		var char_grid := GridContainer.new()
		char_grid.columns = 3
		char_grid.add_theme_constant_override("h_separation", 16)
		char_grid.add_theme_constant_override("v_separation", 6)
		content.add_child(char_grid)
		var char_arr: Array = cfg.get("char_voice_enabled", [true, true, true, true, true, true])
		for ci in 6:
			var cb := CheckBox.new()
			cb.text = I18n.tr_key(lang, "cfg_char_%d" % ci)
			cb.button_pressed = bool(char_arr[ci]) if ci < char_arr.size() else true
			cb.custom_minimum_size = Vector2(180, 38)
			_style_checkbox(cb)
			cb.toggled.connect(func(v):
				var arr: Array = cfg.get("char_voice_enabled", [true, true, true, true, true, true])
				arr[ci] = v
				cfg["char_voice_enabled"] = arr
				emit_cfg.call()
			)
			char_grid.add_child(cb)

		_add_check(content, I18n.tr_key(lang, "cfg_bgm_on"), bool(cfg.get("bgm_on", true)), func(v): cfg["bgm_on"] = v; emit_cfg.call())
		_add_check(content, I18n.tr_key(lang, "cfg_se_on"), bool(cfg.get("se_on", true)), func(v): cfg["se_on"] = v; emit_cfg.call())
		_add_check(content, I18n.tr_key(lang, "cfg_loop_se_on"), bool(cfg.get("loop_se_on", true)), func(v): cfg["loop_se_on"] = v; emit_cfg.call())
		_add_check(content, I18n.tr_key(lang, "cfg_fade_on"), bool(cfg.get("effect_fade_on", true)), func(v): cfg["effect_fade_on"] = v; emit_cfg.call())
		_add_check(content, I18n.tr_key(lang, "cfg_wipe_on"), bool(cfg.get("effect_wipe_on", true)), func(v): cfg["effect_wipe_on"] = v; emit_cfg.call())
		_add_check(content, I18n.tr_key(lang, "cfg_skip_fx"), bool(cfg.get("skip_effect_on_key", true)), func(v): cfg["skip_effect_on_key"] = v; emit_cfg.call())
	elif _cfg_tab == 1:
		# 分类 2：消息与控制
		_add_check(content, I18n.tr_key(lang, "cfg_force_skip"), bool(cfg.get("force_skip_unread", false)), func(v): cfg["force_skip_unread"] = v; emit_cfg.call())
		_add_check(content, I18n.tr_key(lang, "cfg_keep_skip"), bool(cfg.get("keep_skip_after_choice", false)), func(v): cfg["keep_skip_after_choice"] = v; emit_cfg.call())
		_add_check(content, I18n.tr_key(lang, "cfg_voice_loop"), bool(cfg.get("voice_infinite_repeat", false)), func(v): cfg["voice_infinite_repeat"] = v; emit_cfg.call())
		_add_check(content, I18n.tr_key(lang, "cfg_auto_wait_v"), bool(cfg.get("auto_wait_voice", true)), func(v): cfg["auto_wait_voice"] = v; emit_cfg.call())
		_add_slider(content, I18n.tr_key(lang, "cfg_auto_speed"), float(cfg.get("auto_speed", 50)), 0.0, 100.0, 1.0, func(v): cfg["auto_speed"] = int(v); emit_cfg.call())
		_add_slider(content, I18n.tr_key(lang, "cfg_text_speed"), float(cfg.get("text_speed", 75)), 0.0, 100.0, 1.0, func(v): cfg["text_speed"] = int(v); emit_cfg.call())
	else:
		# 分类 3：音量、语言热切与鉴赏解锁
		_add_slider(content, I18n.tr_key(lang, "cfg_vol_master"), float(cfg.get("master_volume", 1.0)) * 100.0, 0.0, 100.0, 1.0, func(v): cfg["master_volume"] = v / 100.0; emit_cfg.call())
		_add_vol_row(content, I18n.tr_key(lang, "cfg_vol_bgm"), float(cfg.get("bgm_volume", 0.8)) * 100.0, bool(cfg.get("bgm_mute", false)),
			func(v): cfg["bgm_volume"] = v / 100.0; emit_cfg.call(),
			func(m): cfg["bgm_mute"] = m; emit_cfg.call())
		_add_vol_row(content, I18n.tr_key(lang, "cfg_vol_se"), float(cfg.get("se_volume", 0.85)) * 100.0, bool(cfg.get("se_mute", false)),
			func(v): cfg["se_volume"] = v / 100.0; emit_cfg.call(),
			func(m): cfg["se_mute"] = m; emit_cfg.call())
		_add_vol_row(content, I18n.tr_key(lang, "cfg_vol_voice"), float(cfg.get("voice_volume", 1.0)) * 100.0, bool(cfg.get("voice_mute", false)),
			func(v): cfg["voice_volume"] = v / 100.0; emit_cfg.call(),
			func(m): cfg["voice_mute"] = m; emit_cfg.call())

		var lang_hb := HBoxContainer.new()
		lang_hb.add_theme_constant_override("separation", 12)
		content.add_child(lang_hb)
		var ll := Label.new()
		ll.text = I18n.tr_key(lang, "cfg_language")
		ll.custom_minimum_size = Vector2(180, 40)
		ll.vertical_alignment = VERTICAL_ALIGNMENT_CENTER
		lang_hb.add_child(ll)

		var btn_zh := Button.new()
		btn_zh.text = "简体中文"
		btn_zh.custom_minimum_size = Vector2(130, 42)
		_apply_tab_style(btn_zh, lang == "zh")
		btn_zh.pressed.connect(func(): request_language_changed.emit("zh"))
		lang_hb.add_child(btn_zh)

		var btn_ja := Button.new()
		btn_ja.text = "日本語"
		btn_ja.custom_minimum_size = Vector2(130, 42)
		_apply_tab_style(btn_ja, lang == "ja")
		btn_ja.pressed.connect(func(): request_language_changed.emit("ja"))
		lang_hb.add_child(btn_ja)

		var unlock_btn := Button.new()
		unlock_btn.text = I18n.tr_key(lang, "cfg_unlock_all")
		unlock_btn.custom_minimum_size = Vector2(260, 44)
		_style_action_btn(unlock_btn, true)
		unlock_btn.pressed.connect(func():
			show_confirm(I18n.tr_key(lang, "confirm_unlock"), func():
				request_unlock_all.emit()
			)
		)
		content.add_child(unlock_btn)

func _add_check(parent: Control, label: String, pressed_val: bool, on_toggle: Callable) -> void:
	var cb := CheckBox.new()
	cb.text = label
	cb.button_pressed = pressed_val
	cb.custom_minimum_size = Vector2(0, 38)
	cb.add_theme_font_size_override("font_size", 16)
	_style_checkbox(cb)
	cb.toggled.connect(on_toggle)
	parent.add_child(cb)

func _add_slider(parent: Control, label: String, val: float, mn: float, mx: float, step: float, on_change: Callable) -> void:
	var hb := HBoxContainer.new()
	hb.add_theme_constant_override("separation", 10)
	parent.add_child(hb)

	var l := Label.new()
	l.text = label
	l.custom_minimum_size = Vector2(160, 36)
	l.vertical_alignment = VERTICAL_ALIGNMENT_CENTER
	l.add_theme_font_size_override("font_size", 16)
	hb.add_child(l)

	var sl := HSlider.new()
	sl.min_value = mn
	sl.max_value = mx
	sl.step = step
	sl.value = val
	sl.size_flags_horizontal = Control.SIZE_EXPAND_FILL
	sl.custom_minimum_size = Vector2(0, 36)
	hb.add_child(sl)

	var vl := Label.new()
	vl.text = "%d%%" % int(val)
	vl.custom_minimum_size = Vector2(56, 36)
	vl.vertical_alignment = VERTICAL_ALIGNMENT_CENTER
	hb.add_child(vl)

	sl.value_changed.connect(func(v):
		vl.text = "%d%%" % int(v)
		on_change.call(v)
	)

func _add_vol_row(parent: Control, label: String, val: float, muted: bool, on_vol: Callable, on_mute: Callable) -> void:
	var hb := HBoxContainer.new()
	hb.add_theme_constant_override("separation", 10)
	parent.add_child(hb)

	var l := Label.new()
	l.text = label
	l.custom_minimum_size = Vector2(160, 36)
	l.vertical_alignment = VERTICAL_ALIGNMENT_CENTER
	l.add_theme_font_size_override("font_size", 16)
	hb.add_child(l)

	var sl := HSlider.new()
	sl.min_value = 0.0
	sl.max_value = 100.0
	sl.step = 1.0
	sl.value = val
	sl.size_flags_horizontal = Control.SIZE_EXPAND_FILL
	sl.custom_minimum_size = Vector2(0, 36)
	hb.add_child(sl)

	var vl := Label.new()
	vl.text = "%d%%" % int(val)
	vl.custom_minimum_size = Vector2(50, 36)
	vl.vertical_alignment = VERTICAL_ALIGNMENT_CENTER
	hb.add_child(vl)

	sl.value_changed.connect(func(v):
		vl.text = "%d%%" % int(v)
		on_vol.call(v)
	)

	var mc := CheckBox.new()
	mc.text = I18n.tr_key(lang, "cfg_mute")
	mc.button_pressed = muted
	mc.custom_minimum_size = Vector2(96, 36)
	_style_checkbox(mc)
	mc.toggled.connect(on_mute)
	hb.add_child(mc)

# ============================================================================
# 4. CG 鉴赏（5 分页 99 组 / 581 张，单指轻点切差分 + 双指/滚轮缩放）
# ============================================================================
func _build_gallery_body() -> void:
	var raw = JSON.parse_string(engine.get_gallery_json())
	if typeof(raw) != TYPE_DICTIONARY:
		return
	var unlocked: Array = raw.get("cg_unlocked", [])
	var groups: Array = raw.get("tables", {}).get("cg_groups", [])

	var vb := VBoxContainer.new()
	vb.set_anchors_preset(Control.PRESET_FULL_RECT)
	vb.add_theme_constant_override("separation", 8)
	modal_body.add_child(vb)

	var tab_hb := HBoxContainer.new()
	tab_hb.add_theme_constant_override("separation", 8)
	vb.add_child(tab_hb)
	var tkeys := ["tab_rydia", "tab_hilda", "tab_eleanor", "tab_nora", "tab_other"]
	for i in 5:
		var tb := Button.new()
		tb.text = I18n.tr_key(lang, tkeys[i])
		tb.size_flags_horizontal = Control.SIZE_EXPAND_FILL
		tb.custom_minimum_size = Vector2(0, 40)
		_apply_tab_style(tb, i == _gallery_tab)
		tb.pressed.connect(func():
			_gallery_tab = i
			_refresh_active_modal()
		)
		tab_hb.add_child(tb)

	var scroll := ScrollContainer.new()
	scroll.size_flags_horizontal = Control.SIZE_EXPAND_FILL
	scroll.size_flags_vertical = Control.SIZE_EXPAND_FILL
	vb.add_child(scroll)

	var grid := GridContainer.new()
	grid.columns = 5
	grid.size_flags_horizontal = Control.SIZE_EXPAND_FILL
	grid.add_theme_constant_override("h_separation", 12)
	grid.add_theme_constant_override("v_separation", 10)
	scroll.add_child(grid)

	var locked_info := cache.get_parts("menu_cg_notseen.parts")
	var locked_tex: Texture2D = locked_info.get("tex", null)

	for grp in groups:
		if int(grp.get("tab", 0)) != _gallery_tab:
			continue
		var cgs: Array = grp.get("cgs", [])
		var avail_files: Array[String] = []
		for cg in cgs:
			var eidx: int = int(cg.get("env_idx", -1))
			if eidx >= 0 and eidx < unlocked.size() and bool(unlocked[eidx]):
				avail_files.append(str(cg.get("cg_file", "")))

		var btn := Button.new()
		btn.custom_minimum_size = Vector2(124, 96)
		btn.disabled = avail_files.is_empty()

		var cvb := VBoxContainer.new()
		cvb.set_anchors_preset(Control.PRESET_FULL_RECT)
		cvb.offset_left = 4
		cvb.offset_right = -4
		cvb.offset_top = 4
		cvb.offset_bottom = -4
		cvb.mouse_filter = Control.MOUSE_FILTER_IGNORE
		btn.add_child(cvb)

		var tr := TextureRect.new()
		tr.custom_minimum_size = Vector2(104, 68)
		tr.expand_mode = TextureRect.EXPAND_IGNORE_SIZE
		tr.stretch_mode = TextureRect.STRETCH_KEEP_ASPECT_CENTERED
		tr.mouse_filter = Control.MOUSE_FILTER_IGNORE
		if avail_files.is_empty():
			tr.texture = locked_tex
		else:
			var tinfo := cache.get_parts(str(grp.get("thumb_parts", "")))
			tr.texture = tinfo.get("tex", locked_tex)
		cvb.add_child(tr)

		var cnt := Label.new()
		cnt.horizontal_alignment = HORIZONTAL_ALIGNMENT_CENTER
		cnt.add_theme_font_size_override("font_size", 12)
		cnt.mouse_filter = Control.MOUSE_FILTER_IGNORE
		cnt.text = "%d / %d" % [avail_files.size(), cgs.size()]
		cvb.add_child(cnt)

		if not avail_files.is_empty():
			btn.pressed.connect(func():
				_open_cg_viewer(avail_files)
			)
		grid.add_child(btn)

func _open_cg_viewer(files: Array[String]) -> void:
	_cg_group_files = files
	_cg_group_idx = 0
	_cg_zoom = 1.0
	_cg_pan = Vector2.ZERO
	_cg_touch_pts.clear()
	cg_viewer_hint.text = I18n.tr_key(lang, "cg_viewer_hint")
	cg_viewer_back_btn.text = I18n.tr_key(lang, "close_btn")
	_show_cg_viewer_index(0)
	cg_viewer.visible = true

func _show_cg_viewer_index(idx: int) -> void:
	if _cg_group_files.is_empty():
		return
	_cg_group_idx = idx % _cg_group_files.size()
	var fname := _cg_group_files[_cg_group_idx]
	# CG 鉴赏无 CGW 切换，始终显示原版原画
	var d: Dictionary = engine.get_cg_image(fname, false)
	_cg_tex_cache = AssetCache.upload_reuse(_cg_tex_cache, d)
	cg_viewer_tex.texture = _cg_tex_cache
	cg_viewer_count.text = "%d / %d" % [_cg_group_idx + 1, _cg_group_files.size()]
	_apply_cg_transform()

func _apply_cg_transform() -> void:
	_cg_zoom = clampf(_cg_zoom, 1.0, 3.0)
	var max_x := maxf(0.0, (800.0 * (_cg_zoom - 1.0)) * 0.5)
	var max_y := maxf(0.0, (600.0 * (_cg_zoom - 1.0)) * 0.5)
	_cg_pan.x = clampf(_cg_pan.x, -max_x, max_x)
	_cg_pan.y = clampf(_cg_pan.y, -max_y, max_y)
	cg_viewer_tex.scale = Vector2(_cg_zoom, _cg_zoom)
	cg_viewer_tex.position = _cg_pan

func _on_cg_viewer_input(event: InputEvent) -> void:
	if event is InputEventMouseButton and event.device == InputEvent.DEVICE_ID_EMULATION:
		return
	if event is InputEventScreenTouch:
		if event.pressed:
			_cg_touch_pts[event.index] = event.position
			if _cg_touch_pts.size() == 1:
				_cg_tap_start_pos = event.position
				_cg_dragged = false
			elif _cg_touch_pts.size() == 2:
				var ks := _cg_touch_pts.keys()
				_cg_pinch_dist = (_cg_touch_pts[ks[0]] as Vector2).distance_to(_cg_touch_pts[ks[1]])
				_cg_dragged = true
		else:
			var was_single := (_cg_touch_pts.size() == 1)
			_cg_touch_pts.erase(event.index)
			if was_single and not _cg_dragged and event.position.distance_to(_cg_tap_start_pos) < 18.0:
				_show_cg_viewer_index(_cg_group_idx + 1)
	elif event is InputEventScreenDrag:
		_cg_touch_pts[event.index] = event.position
		if _cg_touch_pts.size() == 2:
			var ks := _cg_touch_pts.keys()
			var dist := (_cg_touch_pts[ks[0]] as Vector2).distance_to(_cg_touch_pts[ks[1]])
			if _cg_pinch_dist > 10.0:
				_cg_zoom *= dist / _cg_pinch_dist
				_apply_cg_transform()
			_cg_pinch_dist = dist
			_cg_dragged = true
		elif _cg_touch_pts.size() == 1 and _cg_zoom > 1.01:
			_cg_pan += event.relative
			_apply_cg_transform()
			_cg_dragged = true
	elif event is InputEventMouseButton and event.pressed:
		if event.button_index == MOUSE_BUTTON_LEFT:
			_show_cg_viewer_index(_cg_group_idx + 1)
		elif event.button_index == MOUSE_BUTTON_RIGHT:
			cg_viewer.visible = false
		elif event.button_index == MOUSE_BUTTON_WHEEL_UP:
			_cg_zoom += 0.25
			_apply_cg_transform()
		elif event.button_index == MOUSE_BUTTON_WHEEL_DOWN:
			_cg_zoom -= 0.25
			_apply_cg_transform()

# ============================================================================
# 5. H 场景回想（5 分页 67 场）
# ============================================================================
func _build_event_body() -> void:
	var raw = JSON.parse_string(engine.get_gallery_json())
	if typeof(raw) != TYPE_DICTIONARY:
		return
	var unlocked: Array = raw.get("reco_unlocked", [])
	var scenes: Array = raw.get("tables", {}).get("reco_scenes", [])

	var vb := VBoxContainer.new()
	vb.set_anchors_preset(Control.PRESET_FULL_RECT)
	vb.add_theme_constant_override("separation", 8)
	modal_body.add_child(vb)

	var tab_hb := HBoxContainer.new()
	tab_hb.add_theme_constant_override("separation", 8)
	vb.add_child(tab_hb)
	var tkeys := ["tab_rydia", "tab_hilda", "tab_eleanor", "tab_nora", "tab_other"]
	for i in 5:
		var tb := Button.new()
		tb.text = I18n.tr_key(lang, tkeys[i])
		tb.size_flags_horizontal = Control.SIZE_EXPAND_FILL
		tb.custom_minimum_size = Vector2(0, 40)
		_apply_tab_style(tb, i == _event_tab)
		tb.pressed.connect(func():
			_event_tab = i
			_refresh_active_modal()
		)
		tab_hb.add_child(tb)

	var scroll := ScrollContainer.new()
	scroll.size_flags_horizontal = Control.SIZE_EXPAND_FILL
	scroll.size_flags_vertical = Control.SIZE_EXPAND_FILL
	vb.add_child(scroll)

	var grid := GridContainer.new()
	grid.columns = 4
	grid.size_flags_horizontal = Control.SIZE_EXPAND_FILL
	grid.add_theme_constant_override("h_separation", 12)
	grid.add_theme_constant_override("v_separation", 10)
	scroll.add_child(grid)

	var locked_tex: Texture2D = cache.get_parts("menu_cg_notseen.parts").get("tex", null)
	for sc in scenes:
		if int(sc.get("tab", 0)) != _event_tab:
			continue
		var ridx: int = int(sc.get("idx", -1))
		var is_open: bool = ridx >= 0 and ridx < unlocked.size() and bool(unlocked[ridx])
		var scr_name: String = str(sc.get("scr", ""))

		var btn := Button.new()
		btn.custom_minimum_size = Vector2(158, 102)
		btn.disabled = not is_open

		var cvb := VBoxContainer.new()
		cvb.set_anchors_preset(Control.PRESET_FULL_RECT)
		cvb.offset_left = 5
		cvb.offset_right = -5
		cvb.offset_top = 4
		cvb.offset_bottom = -4
		cvb.mouse_filter = Control.MOUSE_FILTER_IGNORE
		btn.add_child(cvb)

		var tr := TextureRect.new()
		tr.custom_minimum_size = Vector2(128, 68)
		tr.expand_mode = TextureRect.EXPAND_IGNORE_SIZE
		tr.stretch_mode = TextureRect.STRETCH_KEEP_ASPECT_CENTERED
		tr.mouse_filter = Control.MOUSE_FILTER_IGNORE
		tr.texture = cache.get_parts(str(sc.get("thumb_parts", ""))).get("tex", locked_tex) if is_open else locked_tex
		cvb.add_child(tr)

		var lbl := Label.new()
		lbl.size_flags_horizontal = Control.SIZE_EXPAND_FILL
		lbl.horizontal_alignment = HORIZONTAL_ALIGNMENT_CENTER
		lbl.clip_text = true
		lbl.text_overrun_behavior = TextServer.OVERRUN_TRIM_ELLIPSIS
		lbl.add_theme_font_size_override("font_size", 12)
		lbl.mouse_filter = Control.MOUSE_FILTER_IGNORE
		lbl.text = "#%02d %s" % [ridx + 1, _format_reco_title(scr_name) if is_open else "???"]
		cvb.add_child(lbl)

		if is_open:
			btn.pressed.connect(func():
				close_all()
				request_start_reco.emit(scr_name)
			)
		grid.add_child(btn)

# ============================================================================
# 6. BGM 音乐鉴赏（17 首）
# ============================================================================
func _build_music_body() -> void:
	var raw = JSON.parse_string(engine.get_gallery_json())
	if typeof(raw) != TYPE_DICTIONARY:
		return
	var tracks: Array = raw.get("tables", {}).get("bgm_tracks", [])

	var vb := VBoxContainer.new()
	vb.set_anchors_preset(Control.PRESET_FULL_RECT)
	vb.add_theme_constant_override("separation", 10)
	modal_body.add_child(vb)

	var top_hb := HBoxContainer.new()
	vb.add_child(top_hb)
	var now_lbl := Label.new()
	now_lbl.size_flags_horizontal = Control.SIZE_EXPAND_FILL
	now_lbl.add_theme_font_size_override("font_size", 17)
	now_lbl.text = I18n.tr_key(lang, "music_playing") + (_music_playing_file if not _music_playing_file.is_empty() else I18n.tr_key(lang, "music_none"))
	top_hb.add_child(now_lbl)

	var stop_btn := Button.new()
	stop_btn.text = I18n.tr_key(lang, "music_stop")
	stop_btn.custom_minimum_size = Vector2(120, 40)
	_style_action_btn(stop_btn, false)
	stop_btn.pressed.connect(func():
		_music_playing_file = ""
		request_stop_bgm.emit()
		_refresh_active_modal()
	)
	top_hb.add_child(stop_btn)

	var scroll := ScrollContainer.new()
	scroll.size_flags_horizontal = Control.SIZE_EXPAND_FILL
	scroll.size_flags_vertical = Control.SIZE_EXPAND_FILL
	vb.add_child(scroll)

	var grid := GridContainer.new()
	grid.columns = 2
	grid.size_flags_horizontal = Control.SIZE_EXPAND_FILL
	grid.add_theme_constant_override("h_separation", 10)
	grid.add_theme_constant_override("v_separation", 8)
	scroll.add_child(grid)

	for trk in tracks:
		var idx: int = int(trk.get("idx", 0))
		var bfile: String = str(trk.get("file", ""))
		var title: String = str(trk.get("title_cn" if lang == "zh" else "title_jp", bfile))
		var b := Button.new()
		b.size_flags_horizontal = Control.SIZE_EXPAND_FILL
		b.custom_minimum_size = Vector2(320, 44)
		b.alignment = HORIZONTAL_ALIGNMENT_LEFT
		_style_action_btn(b, _music_playing_file == bfile)
		var prefix := "▶ " if _music_playing_file == bfile else "   "
		b.text = "%s%02d. %s" % [prefix, idx + 1, title]
		b.pressed.connect(func():
			_music_playing_file = bfile
			request_play_bgm.emit(bfile)
			_refresh_active_modal()
		)
		grid.add_child(b)

# ============================================================================
# 7. 操作帮助界面
# ============================================================================
func _build_help_body() -> void:
	var lbl := Label.new()
	lbl.set_anchors_preset(Control.PRESET_FULL_RECT)
	lbl.autowrap_mode = TextServer.AUTOWRAP_WORD_SMART
	lbl.add_theme_font_size_override("font_size", 16)
	lbl.text = I18n.tr_key(lang, "help_body")
	modal_body.add_child(lbl)

func _input(event: InputEvent) -> void:
	if not is_any_open():
		return
	if event is InputEventMouseButton and event.device != InputEvent.DEVICE_ID_EMULATION:
		if event.button_index == MOUSE_BUTTON_RIGHT and event.pressed:
			# cg_viewer 内部自行处理右键，避免同一事件二次关闭把底层鉴赏页也关掉
			if cg_viewer != null and cg_viewer.visible:
				return
			if close_top_or_all():
				get_viewport().set_input_as_handled()

func _process(delta: float) -> void:
	if _toast_timer > 0.0:
		_toast_timer -= delta
		if _toast_timer <= 0.0:
			toast_panel.visible = false
