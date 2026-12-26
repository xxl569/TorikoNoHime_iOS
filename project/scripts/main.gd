extends Control
## 《虜ノ姫 ～淫魔の調律～》Godot 4.3 无状态哑终端主控脚本
## 单向数据流：所有剧本/变量/调律/存档/合图唯一真相源位于 Rust `GdVmEngine`

const I18n = preload("res://scripts/i18n.gd")
const AssetCache = preload("res://scripts/asset_cache.gd")
const AudioController = preload("res://scripts/audio_controller.gd")
const StageView = preload("res://scripts/stage_view.gd")
const ModalsUI = preload("res://scripts/modals_ui.gd")

const VIEW_W := 800
const VIEW_H := 600
const TAP_DEBOUNCE_MS := 85

var engine: Object
var cache: AssetCache
var audio: AudioController
var stage: StageView
var modals: ModalsUI

# 顶层层次 (严格单调 Z-Index)
# StageView(0..12) < DialogueUI(20) < ChoiceLayer(35) < TuneBoardUI(45) < TopCorner/SystemBar(48..49) < MovieLayer(50) < TitleUI(55) < Modals(60..100)
var stage_click_catcher: Control
var dialogue_ui: Control
var name_panel: PanelContainer
var name_lbl: Label
var msg_bg_rect: TextureRect
var msg_rtl: RichTextLabel
var msg_go_rect: TextureRect
var bottom_bar_btns: Dictionary = {} # key -> Button
var _bottom_btn_visuals: Dictionary = {} # key -> { "rect", "tex_n", "tex_h", "cap_bg" }

var top_corner_bar: Control
var lang_corner_btn: Button
var menu_corner_btn: Button
var system_bar_panel: PanelContainer
var sys_btns: Dictionary = {}

var choice_layer: Control
var choice_vbox: VBoxContainer

var tune_ui: Control
var tune_bg_rect: TextureRect
var tune_top_bar: PanelContainer
var tune_header_lbl: Label
var tune_sub_lbl: Label
var tune_pts_lbl: Label
var tune_info_lbl: Label
var tune_back_btn: Button
var tune_pts_right_lbl: Label
var tune_heroine_box: Control
var tune_grid_box: Control
var tune_digit_tens: TextureRect
var tune_digit_ones: TextureRect
var _selected_tune_node: int = -1

var movie_layer: Control
var movie_player: VideoStreamPlayer

var title_ui: Control
var title_bg_rect: TextureRect
var title_btns: Dictionary = {}
var title_lang_btn: Button

# 运行态纯 UI 表现控制（绝不存任何业务/剧情状态）
var _config: Dictionary = {}
var _lang: String = "zh"
var _last_state: Dictionary = {}
var _wait_state_kind: String = "AtTitle"
var _ui_hidden: bool = false
var _auto_mode: bool = false
var _skip_mode: bool = false
var _ctrl_skip_held: bool = false
var _ctrl_skip_suppressed: bool = false
var _is_recollection: bool = false
var _last_voice_name: String = ""

# 逐字显示 / 翻页动画 / Wait 计时 / Auto 计时
var _typewriter_chars: float = 0.0
var _typewriter_total: int = 0
var _wait_timer: float = 0.0
var _auto_timer: float = 0.0
var _skip_timer: float = 0.0
var _go_anim_time: float = 0.0
var _go_frames: Array[Texture2D] = []

# 触控防双触发、双指隐框与单指上滑呼履历
var _last_tap_msec: int = 0
var _consume_next_release: bool = false
var _touch_points: Dictionary = {}
var _two_finger_armed: bool = false
var _swipe_start_pos: Vector2 = Vector2.ZERO
var _swipe_consumed: bool = false
var _in_step_coroutine: bool = false

# 命令行直跳参数
var _arg_script: String = ""
var _arg_block: int = 0
var _arg_save_dir: String = ""
var _arg_pak_path: String = ""
var _arg_lang: String = ""
var _arg_unlock_all: bool = false
var _arg_inspect_slot: bool = false
var _op_ogv_path: String = ""
var _engine_booted: bool = false
var _byoa_guide_layer: Control = null
var _byoa_status_lbl: Label = null

func _ready() -> void:
	position = Vector2.ZERO
	size = Vector2(VIEW_W, VIEW_H)
	_parse_cli_args()

	if not ClassDB.class_exists(&"GdVmEngine"):
		push_error("[Main] GDExtension 类 GdVmEngine 未加载，请检查原生扩展库")
		_show_byoa_guide("未加载原生扩展 GdVmEngine，请确认使用完整构建的客户端。")
		return

	_try_boot_engine()

func _try_boot_engine() -> bool:
	if _engine_booted:
		return true

	var pak_p := _resolve_pak_path()
	var save_p := _resolve_save_dir()
	_op_ogv_path = _resolve_op_ogv_path(pak_p)

	if pak_p.is_empty() or not FileAccess.file_exists(pak_p):
		_show_byoa_guide("当前未检测到外置资源包 toriko.tnhpak。")
		return false

	if engine == null:
		engine = ClassDB.instantiate(&"GdVmEngine")
		add_child(engine)

	if not engine.init_engine(pak_p, save_p):
		push_error("[Main] GdVmEngine 初始化失败: pak=%s save=%s" % [pak_p, save_p])
		_show_byoa_guide("检测到资源包但挂载失败，请确认 toriko.tnhpak 完整未损坏。\n路径: %s" % pak_p)
		return false

	if _byoa_guide_layer != null and is_instance_valid(_byoa_guide_layer):
		_byoa_guide_layer.queue_free()
		_byoa_guide_layer = null
		_byoa_status_lbl = null

	_engine_booted = true
	cache = AssetCache.new(engine)
	_load_embedded_subset_font()

	audio = AudioController.new()
	add_child(audio)
	audio.setup(engine)

	stage = StageView.new()
	add_child(stage)
	stage.setup(engine, cache, _arg_inspect_slot)
	stage.transition_finished.connect(_on_stage_anim_done)
	stage.scroll_finished.connect(_on_stage_anim_done)

	_build_stage_click_catcher()
	_build_dialogue_ui()
	_build_system_bar()
	_build_choice_layer()
	_build_tune_ui()
	_build_movie_layer()
	_build_title_ui()

	modals = ModalsUI.new()
	add_child(modals)
	modals.setup(engine, cache)
	modals.modal_opened.connect(_on_modal_opened)
	modals.modal_closed.connect(_on_modal_closed)
	modals.request_save_slot.connect(_on_request_save_slot)
	modals.request_load_slot.connect(_on_request_load_slot)
	modals.request_play_voice.connect(func(v: String): audio.play_voice(v))
	modals.request_start_reco.connect(_on_start_recollection)
	modals.request_play_bgm.connect(func(b: String): audio.play_bgm(b, true))
	modals.request_stop_bgm.connect(func(): audio.stop_bgm())
	modals.request_config_changed.connect(_on_config_changed)
	modals.request_language_changed.connect(_on_language_changed)
	modals.request_unlock_all.connect(_on_unlock_all)

	if not _arg_lang.is_empty():
		engine.set_language(_arg_lang)
	if _arg_unlock_all:
		engine.unlock_all_gallery()

	_reload_config_and_lang()
	_apply_safe_area_corners()

	# 启动路由：优先响应 --script 直跳断点，否则从原版标题启动
	if not _arg_script.is_empty():
		title_ui.visible = false
		if engine.jump_to_script(_arg_script, _arg_block):
			_pump_vm(false)
		else:
			push_error("[Main] 无法直跳脚本: %s @ %d" % [_arg_script, _arg_block])
			_enter_title()
	else:
		_enter_title()
	return true

func _show_byoa_guide(status_msg: String) -> void:
	if _byoa_guide_layer != null and is_instance_valid(_byoa_guide_layer):
		if _byoa_status_lbl != null:
			_byoa_status_lbl.text = status_msg
		return

	var sf := SystemFont.new()
	sf.font_names = PackedStringArray(["PingFang SC", "Hiragino Sans GB", "Heiti SC", "Microsoft YaHei", "Sans-Serif"])
	var fallback_th := Theme.new()
	fallback_th.default_font = sf
	fallback_th.default_font_size = 18
	self.theme = fallback_th

	_byoa_guide_layer = Control.new()
	_byoa_guide_layer.size = Vector2(VIEW_W, VIEW_H)
	_byoa_guide_layer.z_index = 120
	add_child(_byoa_guide_layer)

	var bg := ColorRect.new()
	bg.size = Vector2(VIEW_W, VIEW_H)
	bg.color = Color(0.07, 0.05, 0.09, 1.0)
	_byoa_guide_layer.add_child(bg)

	var panel := PanelContainer.new()
	panel.position = Vector2(70, 55)
	panel.size = Vector2(660, 490)
	var sb := StyleBoxFlat.new()
	sb.bg_color = Color(0.13, 0.10, 0.17, 0.96)
	sb.border_color = Color(0.72, 0.56, 0.85, 0.85)
	sb.set_border_width_all(2)
	sb.set_corner_radius_all(12)
	sb.set_content_margin_all(24)
	panel.add_theme_stylebox_override("panel", sb)
	_byoa_guide_layer.add_child(panel)

	var vb := VBoxContainer.new()
	vb.add_theme_constant_override("separation", 14)
	panel.add_child(vb)

	var title := Label.new()
	title.text = "《虜ノ姫 ～淫魔の調律～》外置资源导入指引 (BYOA)"
	title.add_theme_font_size_override("font_size", 22)
	title.add_theme_color_override("font_color", Color(0.98, 0.90, 0.96))
	title.horizontal_alignment = HORIZONTAL_ALIGNMENT_CENTER
	vb.add_child(title)

	var body := Label.new()
	body.autowrap_mode = TextServer.AUTOWRAP_WORD_SMART
	body.add_theme_font_size_override("font_size", 16)
	body.add_theme_color_override("font_color", Color(0.90, 0.88, 0.94))
	body.text = "请将以下 2 个外置资源文件放入本应用文档目录：\n" + \
		"  1. toriko.tnhpak（主资源包，约 517 MB）\n" + \
		"  2. toriko_op.ogv（OP 动画，约 33 MB）\n\n" + \
		"iPhone 导入方式（任选其一）：\n" + \
		"  • 文件 App：「我的 iPhone」→「虜ノ姫」根目录（或新建 assets 文件夹）\n" + \
		"  • 爱思助手：「应用游戏」→「虜ノ姫」→「浏览」→「Documents/」\n\n" + \
		"拷入完成后切换回本应用会自动重新扫描，或点击下方按钮立即启动。"
	vb.add_child(body)

	_byoa_status_lbl = Label.new()
	_byoa_status_lbl.autowrap_mode = TextServer.AUTOWRAP_WORD_SMART
	_byoa_status_lbl.add_theme_font_size_override("font_size", 15)
	_byoa_status_lbl.add_theme_color_override("font_color", Color(1.0, 0.78, 0.52))
	_byoa_status_lbl.text = status_msg
	vb.add_child(_byoa_status_lbl)

	var spacer := Control.new()
	spacer.size_flags_vertical = Control.SIZE_EXPAND_FILL
	vb.add_child(spacer)

	var btn := Button.new()
	btn.text = "重新扫描并启动游戏"
	btn.custom_minimum_size = Vector2(260, 48)
	btn.size_flags_horizontal = Control.SIZE_SHRINK_CENTER
	btn.add_theme_font_size_override("font_size", 18)
	btn.pressed.connect(func():
		if not _try_boot_engine():
			if _byoa_status_lbl != null:
				_byoa_status_lbl.text = "仍未检测到 toriko.tnhpak，请确认已复制到「我的 iPhone / 虜ノ姫」目录。"
	)
	vb.add_child(btn)

func _parse_cli_args() -> void:
	var args := OS.get_cmdline_user_args()
	if args.is_empty():
		args = OS.get_cmdline_args()
	var i := 0
	while i < args.size():
		var a := args[i]
		if a == "--script" and i + 1 < args.size():
			_arg_script = args[i + 1]
			i += 2
		elif a == "--block" and i + 1 < args.size():
			_arg_block = int(args[i + 1])
			i += 2
		elif a == "--save-dir" and i + 1 < args.size():
			_arg_save_dir = args[i + 1]
			i += 2
		elif a == "--pak" and i + 1 < args.size():
			_arg_pak_path = args[i + 1]
			i += 2
		elif a == "--lang" and i + 1 < args.size():
			_arg_lang = args[i + 1]
			i += 2
		elif a == "--unlock-all":
			_arg_unlock_all = true
			i += 1
		elif a == "--inspect-slot":
			_arg_inspect_slot = true
			i += 1
		else:
			i += 1

func _find_file_icase(dir_path: String, target_lower: String) -> String:
	var da := DirAccess.open(dir_path)
	if da == null:
		return ""
	da.list_dir_begin()
	var fn := da.get_next()
	while not fn.is_empty():
		if not da.current_is_dir() and fn.to_lower() == target_lower:
			da.list_dir_end()
			return dir_path.path_join(fn)
		fn = da.get_next()
	da.list_dir_end()
	return ""

func _resolve_pak_path() -> String:
	if not _arg_pak_path.is_empty() and FileAccess.file_exists(_arg_pak_path):
		return _arg_pak_path
	# 1. iOS / 沙盒 BYOA 路径：user:// 即 <App沙盒>/Documents，兼容根目录、assets/ 及任意一层子目录（忽略大小写）
	var user_root := ProjectSettings.globalize_path("user://").trim_suffix("/")
	var direct_candidates := [
		user_root.path_join("toriko.tnhpak"),
		user_root.path_join("assets/toriko.tnhpak"),
		user_root.path_join("TorikoNoHime_iOS_BYOA/toriko.tnhpak"),
	]
	for cand in direct_candidates:
		if FileAccess.file_exists(cand):
			return cand
	var hit_root := _find_file_icase(user_root, "toriko.tnhpak")
	if not hit_root.is_empty():
		return hit_root
	var udir := DirAccess.open(user_root)
	if udir != null:
		udir.list_dir_begin()
		var sub := udir.get_next()
		while not sub.is_empty():
			if udir.current_is_dir() and not sub.begins_with("."):
				var hit_sub := _find_file_icase(user_root.path_join(sub), "toriko.tnhpak")
				if not hit_sub.is_empty():
					udir.list_dir_end()
					return hit_sub
			sub = udir.get_next()
		udir.list_dir_end()
	# 2. Windows 本地开发工程路径 res://../assets_out/toriko.tnhpak
	var dev_pak := ProjectSettings.globalize_path("res://").path_join("../assets_out/toriko.tnhpak").simplify_path()
	if FileAccess.file_exists(dev_pak):
		return dev_pak
	# 3. 可执行文件同级目录
	var exe_pak := OS.get_executable_path().get_base_dir().path_join("assets/toriko.tnhpak")
	if FileAccess.file_exists(exe_pak):
		return exe_pak
	return ""

func _resolve_op_ogv_path(pak_p: String) -> String:
	if not pak_p.is_empty():
		var base_dir := pak_p.get_base_dir()
		var direct := base_dir.path_join("toriko_op.ogv")
		if FileAccess.file_exists(direct):
			return direct
		var ic := _find_file_icase(base_dir, "toriko_op.ogv")
		if not ic.is_empty():
			return ic
	var user_root := ProjectSettings.globalize_path("user://").trim_suffix("/")
	for d in [user_root, user_root.path_join("assets"), user_root.path_join("movie")]:
		var hit := _find_file_icase(d, "toriko_op.ogv")
		if not hit.is_empty():
			return hit
	return ""

func _resolve_save_dir() -> String:
	if not _arg_save_dir.is_empty():
		return _arg_save_dir
	return ProjectSettings.globalize_path("user://saves")

func _load_embedded_subset_font() -> void:
	var font_bytes: PackedByteArray = engine.get_font_bytes()
	if font_bytes.is_empty():
		return
	var ff := FontFile.new()
	ff.data = font_bytes
	ff.antialiasing = TextServer.FONT_ANTIALIASING_GRAY
	ff.subpixel_positioning = TextServer.SUBPIXEL_POSITIONING_AUTO
	var th := Theme.new()
	th.default_font = ff
	th.default_font_size = 18
	self.theme = th

func _apply_safe_area_corners() -> void:
	# 4.7"/5.5" 横屏 4:3 居中渲染时，顶部角标内缩避让状态栏
	var safe := DisplayServer.get_display_safe_area()
	var top_pad := 4.0
	if safe.position.y > 0:
		top_pad = 8.0
	if top_corner_bar != null:
		top_corner_bar.position = Vector2(0, top_pad)

func _notification(what: int) -> void:
	if what == NOTIFICATION_APPLICATION_PAUSED or what == NOTIFICATION_WM_WINDOW_FOCUS_OUT or what == NOTIFICATION_APPLICATION_FOCUS_OUT:
		if _engine_booted:
			_reset_auto_skip_state(true)
			if what == NOTIFICATION_APPLICATION_PAUSED and audio != null:
				audio.on_app_paused()
	elif what == NOTIFICATION_APPLICATION_RESUMED or what == NOTIFICATION_APPLICATION_FOCUS_IN:
		if not _engine_booted:
			_try_boot_engine()
		elif what == NOTIFICATION_APPLICATION_RESUMED and audio != null:
			audio.on_app_resumed()
	elif what == NOTIFICATION_WM_CLOSE_REQUEST:
		get_tree().quit()

func _exit_tree() -> void:
	_go_frames.clear()
	if audio != null:
		audio.stop_bgm()
		audio.stop_voice()
		audio.stop_all_se()
		audio.engine = null
	if stage != null:
		stage.engine = null
		stage.cache = null
	if modals != null:
		modals.engine = null
		modals.cache = null
	if cache != null:
		cache.clear_parts_cache()
		cache.engine = null
		cache = null

# ============================================================================
# UI 节点树搭建（全部固定节点、严禁运行时动态 add_child 立绘）
# ============================================================================
func _build_stage_click_catcher() -> void:
	stage_click_catcher = Control.new()
	stage_click_catcher.position = Vector2.ZERO
	stage_click_catcher.size = Vector2(VIEW_W, VIEW_H)
	stage_click_catcher.z_index = 18
	stage_click_catcher.mouse_filter = Control.MOUSE_FILTER_STOP
	stage_click_catcher.gui_input.connect(_on_stage_gui_input)
	add_child(stage_click_catcher)

func _build_dialogue_ui() -> void:
	dialogue_ui = Control.new()
	dialogue_ui.position = Vector2.ZERO
	dialogue_ui.size = Vector2(VIEW_W, VIEW_H)
	dialogue_ui.z_index = 20
	dialogue_ui.visible = false
	dialogue_ui.mouse_filter = Control.MOUSE_FILTER_IGNORE
	add_child(dialogue_ui)

	# 独立人名牌（本作无对话框小头像，绝不脑补头像位；与对话框内缘对齐留呼吸间距）
	name_panel = PanelContainer.new()
	name_panel.position = Vector2(72, 430)
	name_panel.custom_minimum_size = Vector2(140, 34)
	name_panel.visible = false
	name_panel.mouse_filter = Control.MOUSE_FILTER_IGNORE
	var nsb := StyleBoxFlat.new()
	nsb.bg_color = Color(0.10, 0.06, 0.14, 0.90)
	nsb.border_color = Color(0.76, 0.56, 0.66, 0.95)
	nsb.set_border_width_all(2)
	nsb.set_corner_radius_all(6)
	nsb.content_margin_left = 14
	nsb.content_margin_right = 14
	nsb.content_margin_top = 3
	nsb.content_margin_bottom = 3
	name_panel.add_theme_stylebox_override("panel", nsb)
	dialogue_ui.add_child(name_panel)

	name_lbl = Label.new()
	name_lbl.add_theme_font_size_override("font_size", 18)
	name_lbl.add_theme_color_override("font_color", Color(1.0, 0.90, 0.94))
	name_lbl.mouse_filter = Control.MOUSE_FILTER_IGNORE
	name_panel.add_child(name_lbl)

	# 对话框原版底图 message_window.parts (690x120) @ (55, 470)
	msg_bg_rect = TextureRect.new()
	msg_bg_rect.position = Vector2(55, 470)
	msg_bg_rect.size = Vector2(690, 120)
	msg_bg_rect.mouse_filter = Control.MOUSE_FILTER_IGNORE
	var mw_tex := cache.get_parts_pattern_frame("message_window.parts", 0, 0)
	if mw_tex != null:
		msg_bg_rect.texture = mw_tex
	else:
		var fallback := ColorRect.new()
		fallback.size = Vector2(690, 120)
		fallback.color = Color(0.06, 0.04, 0.09, 0.86)
		fallback.mouse_filter = Control.MOUSE_FILTER_IGNORE
		msg_bg_rect.add_child(fallback)
	dialogue_ui.add_child(msg_bg_rect)

	# 正文 RichTextLabel（下移避开对话框顶部蕾丝亮纹，留足换行余量 + 锁定固定行距防跳动）
	msg_rtl = RichTextLabel.new()
	msg_rtl.position = Vector2(76, 488)
	msg_rtl.size = Vector2(624, 72)
	msg_rtl.bbcode_enabled = false
	msg_rtl.scroll_active = false
	msg_rtl.autowrap_mode = TextServer.AUTOWRAP_WORD_SMART
	msg_rtl.mouse_filter = Control.MOUSE_FILTER_IGNORE
	msg_rtl.add_theme_font_size_override("normal_font_size", 19)
	msg_rtl.add_theme_constant_override("line_separation", 4)
	msg_rtl.add_theme_color_override("default_color", Color(0.98, 0.97, 0.99))
	msg_rtl.add_theme_color_override("font_outline_color", Color(0.05, 0.03, 0.07, 0.95))
	msg_rtl.add_theme_constant_override("outline_size", 3)
	dialogue_ui.add_child(msg_rtl)

	# 8 帧等待翻页动画 message_go.parts (30x30 x 8 帧)
	for fi in 8:
		var ftex := cache.get_parts_frame("message_go.parts", fi, 8)
		if ftex != null:
			_go_frames.append(ftex)
	msg_go_rect = TextureRect.new()
	msg_go_rect.position = Vector2(706, 532)
	msg_go_rect.size = Vector2(30, 30)
	msg_go_rect.visible = false
	msg_go_rect.mouse_filter = Control.MOUSE_FILTER_IGNORE
	if not _go_frames.is_empty():
		msg_go_rect.texture = _go_frames[0]
	dialogue_ui.add_child(msg_go_rect)

	# 底栏 6 快捷钮：视觉保留 48x23，透明触控热区外扩至 110x70 (>= 70x70 逻辑 px，互不重叠，严格 STOP)
	var btn_specs := [
		["voice", "button_voice.parts", 4, func(): _replay_current_voice()],
		["skip", "button_skip.parts", 2, func(): _toggle_skip()],
		["qsave", "button_qsave.parts", 2, func(): _do_quick_save()],
		["qload", "button_qload.parts", 2, func(): _ask_quick_load()],
		["back", "button_back.parts", 2, func(): modals.open_modal("backlog")],
		["auto", "button_auto.parts", 2, func(): _toggle_auto()],
	]
	for idx in btn_specs.size():
		var spec: Array = btn_specs[idx]
		var key: String = spec[0]
		var parts_file: String = spec[1]
		var frames: int = spec[2]
		var cb: Callable = spec[3]

		var hit_btn := Button.new()
		hit_btn.position = Vector2(58 + idx * 114, 530)
		hit_btn.size = Vector2(110, 70) # 透明外扩热区 >= 70x70 逻辑像素（4.7" 实测 >= 44x44pt）
		hit_btn.flat = true
		hit_btn.focus_mode = Control.FOCUS_NONE
		hit_btn.mouse_filter = Control.MOUSE_FILTER_STOP
		hit_btn.pressed.connect(cb)
		dialogue_ui.add_child(hit_btn)

		var tex_n: Texture2D
		var tex_h: Texture2D
		if parts_file == "button_voice.parts":
			tex_n = cache.get_parts_pattern_frame(parts_file, 0, 0)
			tex_h = cache.get_parts_pattern_frame(parts_file, 1, 0)
		else:
			tex_n = cache.get_parts_frame(parts_file, 0, frames)
			tex_h = cache.get_parts_frame(parts_file, 1, frames)

		var visual := TextureRect.new()
		visual.position = Vector2(31, 22) # 上移避开底边，给中文胶囊副标签留出清晰呼吸间距
		visual.size = Vector2(48, 23)
		visual.mouse_filter = Control.MOUSE_FILTER_IGNORE
		visual.texture = tex_n
		hit_btn.add_child(visual)

		var cap_bg := PanelContainer.new()
		cap_bg.position = Vector2(18, 46)
		cap_bg.size = Vector2(74, 16)
		cap_bg.mouse_filter = Control.MOUSE_FILTER_IGNORE
		var csb := StyleBoxFlat.new()
		csb.bg_color = Color(0.06, 0.03, 0.10, 0.88)
		csb.border_color = Color(0.62, 0.45, 0.56, 0.72)
		csb.set_border_width_all(1)
		csb.set_corner_radius_all(5)
		cap_bg.add_theme_stylebox_override("panel", csb)
		hit_btn.add_child(cap_bg)

		var cap := Label.new()
		cap.horizontal_alignment = HORIZONTAL_ALIGNMENT_CENTER
		cap.vertical_alignment = VERTICAL_ALIGNMENT_CENTER
		cap.add_theme_font_size_override("font_size", 11)
		cap.add_theme_color_override("font_color", Color(1.0, 0.96, 0.99, 1.0))
		cap.add_theme_color_override("font_outline_color", Color(0.04, 0.02, 0.06, 0.95))
		cap.add_theme_constant_override("outline_size", 2)
		cap.mouse_filter = Control.MOUSE_FILTER_IGNORE
		cap.name = "Cap"
		cap_bg.add_child(cap)

		hit_btn.mouse_entered.connect(func():
			if tex_h != null: visual.texture = tex_h
		)
		hit_btn.mouse_exited.connect(func():
			_refresh_mode_btn_visuals()
		)

		bottom_bar_btns[key] = hit_btn
		_bottom_btn_visuals[key] = { "rect": visual, "tex_n": tex_n, "tex_h": tex_h, "cap_bg": cap_bg }

func _build_system_bar() -> void:
	# 左上/右上 Safe Area 非侵入式角标（Z=48 高于调律界面 Z=45，高度收紧至 y=4..36 绝不侵入 3x12 卡片 y=40）
	top_corner_bar = Control.new()
	top_corner_bar.position = Vector2(0, 4)
	top_corner_bar.size = Vector2(VIEW_W, 38)
	top_corner_bar.z_index = 48
	top_corner_bar.visible = false
	top_corner_bar.mouse_filter = Control.MOUSE_FILTER_IGNORE
	add_child(top_corner_bar)

	lang_corner_btn = _make_corner_pill(Vector2(10, 2), Vector2(108, 30), Vector2(118, 36))
	lang_corner_btn.pressed.connect(_toggle_language_quick)
	top_corner_bar.add_child(lang_corner_btn)

	menu_corner_btn = _make_corner_pill(Vector2(704, 2), Vector2(86, 30), Vector2(96, 36))
	menu_corner_btn.pressed.connect(func():
		system_bar_panel.visible = not system_bar_panel.visible
	)
	top_corner_bar.add_child(menu_corner_btn)

	# 顶部完整系统栏（12 项功能全覆盖，Z=49 确保在调律界面内也能随时存读档/设置/回标题）
	system_bar_panel = PanelContainer.new()
	system_bar_panel.position = Vector2(8, 38)
	system_bar_panel.size = Vector2(784, 52)
	system_bar_panel.z_index = 49
	system_bar_panel.visible = false
	system_bar_panel.mouse_filter = Control.MOUSE_FILTER_STOP
	var sb := StyleBoxFlat.new()
	sb.bg_color = Color(0.08, 0.05, 0.11, 0.94)
	sb.border_color = Color(0.7, 0.5, 0.6, 0.95)
	sb.set_border_width_all(2)
	sb.set_corner_radius_all(6)
	sb.content_margin_left = 6
	sb.content_margin_right = 6
	sb.content_margin_top = 4
	sb.content_margin_bottom = 4
	system_bar_panel.add_theme_stylebox_override("panel", sb)
	add_child(system_bar_panel)

	var hb := HBoxContainer.new()
	hb.add_theme_constant_override("separation", 4)
	system_bar_panel.add_child(hb)

	var sys_specs := [
		["sys_save", func(): system_bar_panel.visible = false; modals.open_modal("save")],
		["sys_load", func(): system_bar_panel.visible = false; modals.open_modal("load")],
		["sys_backsel", func(): system_bar_panel.visible = false; _ask_sel_load()],
		["sys_reco_ret", func(): system_bar_panel.visible = false; _return_from_recollection()],
		["sys_config", func(): system_bar_panel.visible = false; modals.open_modal("config")],
		["sys_help", func(): system_bar_panel.visible = false; modals.open_modal("help")],
		["sys_hide", func(): system_bar_panel.visible = false; _set_ui_hidden(true)],
		["sys_title", func(): system_bar_panel.visible = false; _ask_return_title()],
		["sys_close", func(): system_bar_panel.visible = false],
	]
	for sp in sys_specs:
		var k: String = sp[0]
		var cb: Callable = sp[1]
		var b := Button.new()
		b.size_flags_horizontal = Control.SIZE_EXPAND_FILL
		b.custom_minimum_size = Vector2(68, 40)
		b.focus_mode = Control.FOCUS_NONE
		b.add_theme_font_size_override("font_size", 14)
		b.pressed.connect(cb)
		hb.add_child(b)
		sys_btns[k] = b

func _make_corner_pill(pos: Vector2, vis_sz: Vector2, hit_sz: Vector2) -> Button:
	var b := Button.new()
	b.position = pos
	b.size = hit_sz
	b.flat = true
	b.focus_mode = Control.FOCUS_NONE
	b.mouse_filter = Control.MOUSE_FILTER_STOP
	var pill := PanelContainer.new()
	pill.size = vis_sz
	pill.mouse_filter = Control.MOUSE_FILTER_IGNORE
	var sb := StyleBoxFlat.new()
	sb.bg_color = Color(0.08, 0.05, 0.11, 0.78)
	sb.border_color = Color(0.7, 0.52, 0.62, 0.85)
	sb.set_border_width_all(1)
	sb.set_corner_radius_all(14)
	pill.add_theme_stylebox_override("panel", sb)
	b.add_child(pill)

	var lbl := Label.new()
	lbl.horizontal_alignment = HORIZONTAL_ALIGNMENT_CENTER
	lbl.vertical_alignment = VERTICAL_ALIGNMENT_CENTER
	lbl.add_theme_font_size_override("font_size", 14)
	lbl.mouse_filter = Control.MOUSE_FILTER_IGNORE
	lbl.name = "PillLbl"
	pill.add_child(lbl)
	return b

func _build_choice_layer() -> void:
	# Z=35，底部预留 >= 150px 绝不遮挡底栏 6 钮
	choice_layer = Control.new()
	choice_layer.position = Vector2(100, 140)
	choice_layer.size = Vector2(600, 290)
	choice_layer.z_index = 35
	choice_layer.visible = false
	choice_layer.mouse_filter = Control.MOUSE_FILTER_IGNORE
	add_child(choice_layer)

	choice_vbox = VBoxContainer.new()
	choice_vbox.set_anchors_preset(Control.PRESET_FULL_RECT)
	choice_vbox.alignment = BoxContainer.ALIGNMENT_CENTER
	choice_vbox.add_theme_constant_override("separation", 20)
	choice_vbox.mouse_filter = Control.MOUSE_FILTER_IGNORE
	choice_layer.add_child(choice_vbox)

func _build_tune_ui() -> void:
	# Z=45 调律选人 & 3x12 调教指令盘（严格低于顶部菜单栏 Z=48..49）
	tune_ui = Control.new()
	tune_ui.position = Vector2.ZERO
	tune_ui.size = Vector2(VIEW_W, VIEW_H)
	tune_ui.z_index = 45
	tune_ui.visible = false
	tune_ui.mouse_filter = Control.MOUSE_FILTER_STOP
	tune_ui.gui_input.connect(func(ev: InputEvent):
		if modals.is_any_open():
			return
		if ev is InputEventMouseButton and ev.device != InputEvent.DEVICE_ID_EMULATION:
			if ev.button_index == MOUSE_BUTTON_RIGHT and ev.pressed:
				system_bar_panel.visible = not system_bar_panel.visible
	)
	add_child(tune_ui)

	tune_bg_rect = TextureRect.new()
	tune_bg_rect.size = Vector2(VIEW_W, VIEW_H)
	tune_bg_rect.mouse_filter = Control.MOUSE_FILTER_IGNORE
	tune_ui.add_child(tune_bg_rect)

	var sb := StyleBoxFlat.new()
	sb.bg_color = Color(0.08, 0.05, 0.12, 0.98)
	sb.border_color = Color(0.78, 0.56, 0.68, 0.96)
	sb.set_border_width_all(2)
	sb.set_corner_radius_all(6)
	sb.content_margin_left = 12
	sb.content_margin_right = 12
	sb.content_margin_top = 6
	sb.content_margin_bottom = 6

	tune_heroine_box = Control.new()
	tune_heroine_box.size = Vector2(VIEW_W, VIEW_H)
	tune_heroine_box.visible = false
	tune_heroine_box.mouse_filter = Control.MOUSE_FILTER_IGNORE
	tune_ui.add_child(tune_heroine_box)

	tune_grid_box = Control.new()
	tune_grid_box.size = Vector2(VIEW_W, VIEW_H)
	tune_grid_box.visible = false
	tune_grid_box.mouse_filter = Control.MOUSE_FILTER_IGNORE
	tune_ui.add_child(tune_grid_box)

	# 原版两位数调律点数 tune_point.parts (37x50 x 10 帧)
	tune_digit_tens = TextureRect.new()
	tune_digit_tens.position = Vector2(120, 474)
	tune_digit_tens.size = Vector2(37, 50)
	tune_digit_tens.mouse_filter = Control.MOUSE_FILTER_IGNORE
	tune_ui.add_child(tune_digit_tens)

	tune_digit_ones = TextureRect.new()
	tune_digit_ones.position = Vector2(158, 474)
	tune_digit_ones.size = Vector2(37, 50)
	tune_digit_ones.mouse_filter = Control.MOUSE_FILTER_IGNORE
	tune_ui.add_child(tune_digit_ones)

	# 顶部状态栏默认隐藏（绝不遮挡三位女主头饰与调律盘立绘头脸，消除与底栏重复显示）
	tune_top_bar = PanelContainer.new()
	tune_top_bar.position = Vector2(16, 10)
	tune_top_bar.size = Vector2(246, 104)
	tune_top_bar.z_index = 6
	tune_top_bar.visible = false
	tune_top_bar.add_theme_stylebox_override("panel", sb)
	tune_ui.add_child(tune_top_bar)

	var tvb := VBoxContainer.new()
	tvb.add_theme_constant_override("separation", 3)
	tune_top_bar.add_child(tvb)
	tune_header_lbl = Label.new()
	tune_header_lbl.add_theme_font_size_override("font_size", 17)
	tune_header_lbl.add_theme_color_override("font_color", Color(1.0, 0.90, 0.95))
	tvb.add_child(tune_header_lbl)
	tune_sub_lbl = Label.new()
	tune_sub_lbl.add_theme_font_size_override("font_size", 14)
	tune_sub_lbl.add_theme_color_override("font_color", Color(0.92, 0.88, 0.95))
	tvb.add_child(tune_sub_lbl)
	tune_pts_lbl = Label.new()
	tune_pts_lbl.add_theme_font_size_override("font_size", 15)
	tune_pts_lbl.add_theme_color_override("font_color", Color(1.0, 0.84, 0.56))
	tvb.add_child(tune_pts_lbl)

	# 底部全宽纯不透明信息栏（y=536..600 完整遮蔽原图底部日文红字上沿，左：状态与提示；右：金黄剩余调律点数）
	var bot_sb := sb.duplicate() as StyleBoxFlat
	bot_sb.bg_color = Color(0.07, 0.04, 0.11, 1.0)
	bot_sb.set_corner_radius_all(0)
	bot_sb.border_width_left = 0
	bot_sb.border_width_right = 0
	bot_sb.border_width_bottom = 0
	bot_sb.border_width_top = 2
	bot_sb.content_margin_left = 18
	bot_sb.content_margin_right = 18
	var bot_panel := PanelContainer.new()
	bot_panel.position = Vector2(0, 536)
	bot_panel.size = Vector2(VIEW_W, 64)
	bot_panel.z_index = 6
	bot_panel.add_theme_stylebox_override("panel", bot_sb)
	tune_ui.add_child(bot_panel)

	var bot_hb := HBoxContainer.new()
	bot_hb.add_theme_constant_override("separation", 16)
	bot_panel.add_child(bot_hb)

	tune_info_lbl = Label.new()
	tune_info_lbl.size_flags_horizontal = Control.SIZE_EXPAND_FILL
	tune_info_lbl.vertical_alignment = VERTICAL_ALIGNMENT_CENTER
	tune_info_lbl.horizontal_alignment = HORIZONTAL_ALIGNMENT_LEFT
	tune_info_lbl.clip_text = true
	tune_info_lbl.text_overrun_behavior = TextServer.OVERRUN_TRIM_ELLIPSIS
	tune_info_lbl.add_theme_font_size_override("font_size", 15)
	tune_info_lbl.add_theme_color_override("font_color", Color(0.98, 0.94, 0.97))
	bot_hb.add_child(tune_info_lbl)

	# 脱困/返回选人按钮（当 3x12 调律盘 0 格可选时自动显式高亮，支持旧档自愈）
	tune_back_btn = Button.new()
	tune_back_btn.visible = false
	tune_back_btn.focus_mode = Control.FOCUS_NONE
	tune_back_btn.custom_minimum_size = Vector2(120, 38)
	tune_back_btn.add_theme_font_size_override("font_size", 15)
	tune_back_btn.add_theme_color_override("font_color", Color(1.0, 0.97, 0.92))
	var bksb := StyleBoxFlat.new()
	bksb.bg_color = Color(0.56, 0.20, 0.36, 0.98)
	bksb.border_color = Color(1.0, 0.80, 0.56, 1.0)
	bksb.set_border_width_all(2)
	bksb.set_corner_radius_all(6)
	bksb.content_margin_left = 12; bksb.content_margin_right = 12
	tune_back_btn.add_theme_stylebox_override("normal", bksb)
	var bksbh := bksb.duplicate() as StyleBoxFlat
	bksbh.bg_color = Color(0.72, 0.28, 0.46, 1.0)
	tune_back_btn.add_theme_stylebox_override("hover", bksbh)
	tune_back_btn.pressed.connect(func():
		audio.play_ui_ok()
		_reset_auto_skip_state(true)
		if engine.return_to_tune_heroine():
			_refresh_from_current_state()
	)
	bot_hb.add_child(tune_back_btn)

	tune_pts_right_lbl = Label.new()
	tune_pts_right_lbl.vertical_alignment = VERTICAL_ALIGNMENT_CENTER
	tune_pts_right_lbl.horizontal_alignment = HORIZONTAL_ALIGNMENT_RIGHT
	tune_pts_right_lbl.add_theme_font_size_override("font_size", 17)
	tune_pts_right_lbl.add_theme_color_override("font_color", Color(1.0, 0.86, 0.48))
	bot_hb.add_child(tune_pts_right_lbl)

func _build_movie_layer() -> void:
	movie_layer = Control.new()
	movie_layer.size = Vector2(VIEW_W, VIEW_H)
	movie_layer.z_index = 50
	movie_layer.visible = false
	movie_layer.mouse_filter = Control.MOUSE_FILTER_STOP
	movie_layer.gui_input.connect(func(ev: InputEvent):
		if (ev is InputEventMouseButton and ev.pressed and ev.device != InputEvent.DEVICE_ID_EMULATION) or (ev is InputEventScreenTouch and ev.pressed):
			_stop_movie_and_resume()
	)
	add_child(movie_layer)

	var bg := ColorRect.new()
	bg.size = Vector2(VIEW_W, VIEW_H)
	bg.color = Color.BLACK
	bg.mouse_filter = Control.MOUSE_FILTER_IGNORE
	movie_layer.add_child(bg)

	movie_player = VideoStreamPlayer.new()
	movie_player.size = Vector2(VIEW_W, VIEW_H)
	movie_player.expand = true
	movie_player.bus = &"Movie"
	movie_player.finished.connect(_stop_movie_and_resume)
	movie_layer.add_child(movie_player)

func _build_title_ui() -> void:
	title_ui = Control.new()
	title_ui.size = Vector2(VIEW_W, VIEW_H)
	title_ui.z_index = 55
	title_ui.visible = false
	title_ui.mouse_filter = Control.MOUSE_FILTER_STOP
	add_child(title_ui)

	title_bg_rect = TextureRect.new()
	title_bg_rect.size = Vector2(VIEW_W, VIEW_H)
	title_bg_rect.mouse_filter = Control.MOUSE_FILTER_IGNORE
	title_bg_rect.texture = cache.get_parts_pattern_frame("title_back.parts", 0, 0)
	title_ui.add_child(title_bg_rect)

	# 原版标题 6 钮：遵循 GAME_SYS.EXE (0x4CE608) 精准排布在画面右侧 (x=569)，彻底避开左侧垂直主 Logo
	var tspecs := [
		["title_start", "title_start.parts", func(): audio.play_ui_ok(); _start_new_game()],
		["title_continue", "title_continue.parts", func(): audio.play_ui_ok(); modals.open_modal("load")],
		["title_gallery", "title_gallery.parts", func(): audio.play_ui_ok(); modals.open_modal("gallery")],
		["title_event", "title_event.parts", func(): audio.play_ui_ok(); modals.open_modal("event")],
		["title_music", "title_music.parts", func(): audio.play_ui_ok(); modals.open_modal("music")],
		["title_exit", "title_exit.parts", func(): audio.play_ui_ok(); _ask_exit_game()],
	]
	for i in tspecs.size():
		var sp: Array = tspecs[i]
		var key: String = sp[0]
		var pfile: String = sp[1]
		var cb: Callable = sp[2]

		var btn := Button.new()
		btn.position = Vector2(569, 276 + i * 42)
		btn.size = Vector2(184, 40)
		btn.flat = true
		btn.focus_mode = Control.FOCUS_NONE
		btn.pressed.connect(cb)
		title_ui.add_child(btn)

		var bg_pill := PanelContainer.new()
		bg_pill.position = Vector2.ZERO
		bg_pill.size = Vector2(184, 40)
		bg_pill.mouse_filter = Control.MOUSE_FILTER_IGNORE
		var tsb := StyleBoxFlat.new()
		tsb.bg_color = Color(0.06, 0.03, 0.09, 0.56)
		tsb.border_color = Color(0.72, 0.50, 0.62, 0.45)
		tsb.set_border_width_all(1)
		tsb.set_corner_radius_all(6)
		bg_pill.add_theme_stylebox_override("panel", tsb)
		btn.add_child(bg_pill)

		var tex_n := cache.get_parts_frame(pfile, 0, 2)
		var tex_h := cache.get_parts_frame(pfile, 1, 2)
		var tr := TextureRect.new()
		tr.position = Vector2(12, 2)
		tr.size = Vector2(160, 36)
		tr.mouse_filter = Control.MOUSE_FILTER_IGNORE
		tr.texture = tex_n
		btn.add_child(tr)

		btn.mouse_entered.connect(func():
			if tex_h != null: tr.texture = tex_h
			tsb.bg_color = Color(0.18, 0.08, 0.22, 0.80)
			tsb.border_color = Color(0.95, 0.72, 0.84, 0.90)
		)
		btn.mouse_exited.connect(func():
			if tex_n != null: tr.texture = tex_n
			tsb.bg_color = Color(0.06, 0.03, 0.09, 0.56)
			tsb.border_color = Color(0.72, 0.50, 0.62, 0.45)
		)
		title_btns[key] = btn

	# 标题画面右下角语言一键热切角标（收紧落入原版底部黑带内，不压裙摆）
	title_lang_btn = Button.new()
	title_lang_btn.position = Vector2(640, 552)
	title_lang_btn.size = Vector2(144, 36)
	title_lang_btn.focus_mode = Control.FOCUS_NONE
	title_lang_btn.add_theme_font_size_override("font_size", 15)
	var lsb := StyleBoxFlat.new()
	lsb.bg_color = Color(0.12, 0.07, 0.16, 0.94)
	lsb.border_color = Color(0.80, 0.58, 0.70, 0.92)
	lsb.set_border_width_all(1)
	lsb.set_corner_radius_all(6)
	title_lang_btn.add_theme_stylebox_override("normal", lsb)
	var lsbh := lsb.duplicate() as StyleBoxFlat
	lsbh.bg_color = Color(0.26, 0.13, 0.30, 0.98)
	title_lang_btn.add_theme_stylebox_override("hover", lsbh)
	title_lang_btn.pressed.connect(_toggle_language_quick)
	title_ui.add_child(title_lang_btn)

# ============================================================================
# 标题、主循环与 VM 状态同步
# ============================================================================
func _enter_title() -> void:
	_reset_auto_skip_state(true)
	stage.reset_overlays()
	_ui_hidden = false
	_is_recollection = false
	_wait_state_kind = "AtTitle"
	title_ui.visible = true
	dialogue_ui.visible = false
	top_corner_bar.visible = false
	system_bar_panel.visible = false
	choice_layer.visible = false
	tune_ui.visible = false
	movie_layer.visible = false
	audio.stop_voice()
	audio.stop_all_se()
	audio.play_bgm("タイトル", true)

func _start_new_game() -> void:
	_reset_auto_skip_state(true)
	stage.reset_overlays()
	title_ui.visible = false
	top_corner_bar.visible = true
	audio.stop_bgm()
	audio.stop_all_se()
	if engine.start_new_game():
		_pump_vm(false)

func _on_start_recollection(scr_name: String) -> void:
	_reset_auto_skip_state(true)
	stage.reset_overlays()
	title_ui.visible = false
	top_corner_bar.visible = true
	audio.stop_bgm()
	audio.stop_all_se()
	if engine.start_recollection(scr_name):
		_pump_vm(false)

func _return_from_recollection() -> void:
	_enter_title()
	modals.open_modal("event")

func _pump_vm(fast_skip: bool) -> void:
	if _in_step_coroutine:
		return
	_in_step_coroutine = true
	var raw_json: String = engine.step(fast_skip)
	var parsed = JSON.parse_string(raw_json)
	if typeof(parsed) != TYPE_DICTIONARY or not bool(parsed.get("ok", false)):
		push_error("[Main] VM step 返回异常: %s" % raw_json)
		_in_step_coroutine = false
		return
	await _apply_vm_payload(parsed, fast_skip)
	_in_step_coroutine = false

func _refresh_from_current_state() -> void:
	var raw_json: String = engine.get_state_json()
	var parsed = JSON.parse_string(raw_json)
	if typeof(parsed) == TYPE_DICTIONARY and bool(parsed.get("ok", false)):
		await _apply_vm_payload(parsed, false)
		if _wait_state_kind == "Running":
			await _pump_vm(false)

func _apply_vm_payload(state: Dictionary, fast_skip: bool) -> void:
	_last_state = state
	_is_recollection = bool(state.get("is_recollection", false))
	modals.is_recollection = _is_recollection
	if sys_btns.has("sys_reco_ret"):
		sys_btns["sys_reco_ret"].visible = _is_recollection
	if sys_btns.has("sys_save"):
		sys_btns["sys_save"].disabled = _is_recollection

	var events: Array = state.get("events", [])
	var stage_dict: Dictionary = state.get("stage", {})
	var stage_dirty: bool = bool(state.get("stage_dirty", false))

	var has_transition_event := false
	var trans_spec: Dictionary = {}
	var has_fade_event := false
	var fade_col := Color.BLACK
	var fade_to_opaque := false
	var fade_dur := 0
	var has_scroll_event := false
	var scroll_spec: Dictionary = {}

	# 1. 消费增量事件（合并同批次 BGM 事件防冗余解码；快进期间屏蔽单次 SE 防叠音爆音）
	var bgm_op := "" # "", "play", "stop"
	var bgm_target_name := ""
	var bgm_target_loop := true
	for ev in events:
		if typeof(ev) == TYPE_STRING:
			match ev:
				"StopBgm":
					bgm_op = "stop"
				"StopVoice": audio.stop_voice()
				"ShakeScreen": stage.trigger_shake()
				"HideMsgWin":
					dialogue_ui.visible = false
				"DisableMsgUi":
					dialogue_ui.visible = false
				"AutoSelSave":
					engine.sel_save(_local_timestamp())
				"InstantBlack":
					stage.apply_stage(stage_dict)
		elif typeof(ev) == TYPE_DICTIONARY:
			if ev.has("PlayBgm"):
				var b: Dictionary = ev["PlayBgm"]
				bgm_op = "play"
				bgm_target_name = str(b.get("name", ""))
				bgm_target_loop = bool(b.get("looping", true))
			elif ev.has("PlaySe"):
				var s: Dictionary = ev["PlaySe"]
				var ch_v := int(s.get("ch", 1))
				if not fast_skip or ch_v == 0:
					audio.play_se(ch_v, str(s.get("name", "")), bool(s.get("looping", false)))
			elif ev.has("StopSe"):
				audio.stop_se(int(ev["StopSe"].get("ch", 0)))
			elif ev.has("PlayVoice"):
				var vn: String = str(ev["PlayVoice"].get("name", ""))
				_last_voice_name = vn
				if not fast_skip:
					audio.play_voice(vn)
			elif ev.has("Transition"):
				has_transition_event = true
				trans_spec = ev["Transition"]
			elif ev.has("FadeOutBlack"):
				has_fade_event = true; fade_col = Color.BLACK; fade_to_opaque = true
				fade_dur = int(ev["FadeOutBlack"].get("duration_ms", 500))
			elif ev.has("FadeInBlack"):
				has_fade_event = true; fade_col = Color.BLACK; fade_to_opaque = false
				fade_dur = int(ev["FadeInBlack"].get("duration_ms", 500))
			elif ev.has("FadeOutWhite"):
				has_fade_event = true; fade_col = Color.WHITE; fade_to_opaque = true
				fade_dur = int(ev["FadeOutWhite"].get("duration_ms", 500))
			elif ev.has("FadeInWhite"):
				has_fade_event = true; fade_col = Color.WHITE; fade_to_opaque = false
				fade_dur = int(ev["FadeInWhite"].get("duration_ms", 500))
			elif ev.has("FlashColor"):
				var fc: Dictionary = ev["FlashColor"]
				stage.trigger_flash(int(fc.get("r", 255)), int(fc.get("g", 255)), int(fc.get("b", 255)))
			elif ev.has("ScrollBg"):
				has_scroll_event = true
				scroll_spec = ev["ScrollBg"]

	if bgm_op == "stop":
		audio.stop_bgm()
	elif bgm_op == "play":
		audio.play_bgm(bgm_target_name, bgm_target_loop)

	# 2. 先同步等待态再驱动舞台（防止旧等待态在 await 期间误响应动画信号）
	var ws = state.get("wait_state", "AtTitle")
	_wait_state_kind = _parse_wait_kind(ws)

	# 3. 更新舞台（转场需先抓旧帧再切新帧；卷动必须在 apply_stage 加载长图之后启动）
	if has_transition_event:
		await stage.run_transition(stage_dict, trans_spec)
	else:
		if stage_dirty:
			stage.apply_stage(stage_dict)
		if has_fade_event:
			stage.run_fade(fade_col, fade_to_opaque, fade_dur)
	if has_scroll_event:
		stage.start_scroll(scroll_spec)

	# 4. 刷新对应 UI 层
	title_ui.visible = (_wait_state_kind == "AtTitle")
	top_corner_bar.visible = not title_ui.visible and not _ui_hidden and (_wait_state_kind != "WaitingMovie")
	choice_layer.visible = (_wait_state_kind == "WaitingChoice")
	tune_ui.visible = (_wait_state_kind == "WaitingTuneHeroine" or _wait_state_kind == "WaitingTuneNode")

	match _wait_state_kind:
		"AtTitle":
			_enter_title()
		"RecoEnded":
			_return_from_recollection()
		"ScriptEnded":
			_enter_title()
		"WaitingDialogue":
			_render_dialogue(state.get("dialogue", null), fast_skip)
		"WaitingChoice":
			if not bool(_config.get("keep_skip_after_choice", false)):
				_skip_mode = false
			_auto_mode = false
			_ctrl_skip_held = false
			_refresh_mode_btn_visuals()
			_render_choices(state.get("choices", []))
		"WaitingTimer":
			var dur_ms: int = int((ws as Dictionary)["WaitingTimer"].get("duration_ms", 0))
			_wait_timer = float(dur_ms) / 1000.0
		"WaitingTransition":
			pass # 等待 StageView.transition_finished 信号
		"WaitingScroll":
			pass # 等待 StageView.scroll_finished 信号
		"WaitingMovie":
			_start_movie_playback()
		"WaitingPartSprite":
			_wait_timer = 1.6
		"WaitingTuneHeroine":
			if not bool(_config.get("keep_skip_after_choice", false)):
				_skip_mode = false
			_auto_mode = false
			_ctrl_skip_held = false
			_refresh_mode_btn_visuals()
			dialogue_ui.visible = false
			_render_tune_heroine_select(state)
		"WaitingTuneNode":
			if not bool(_config.get("keep_skip_after_choice", false)):
				_skip_mode = false
			_auto_mode = false
			_ctrl_skip_held = false
			_refresh_mode_btn_visuals()
			dialogue_ui.visible = false
			_render_tune_board(state.get("tune_board", {}))

func _parse_wait_kind(ws) -> String:
	if typeof(ws) == TYPE_STRING:
		return ws
	if typeof(ws) == TYPE_DICTIONARY and not ws.is_empty():
		return str(ws.keys()[0])
	return "Running"

func _render_dialogue(dlg, fast_skip: bool) -> void:
	if typeof(dlg) != TYPE_DICTIONARY:
		dialogue_ui.visible = false
		return
	var msg_disabled: bool = bool(_last_state.get("msg_ui_disabled", false))
	dialogue_ui.visible = (not _ui_hidden) and (not msg_disabled)

	var spk: String = str(dlg.get("speaker", "")).strip_edges()
	var body: String = str(dlg.get("body", "")).strip_edges()
	var voice_val = dlg.get("voice", null)
	_last_voice_name = str(voice_val) if voice_val != null else ""

	name_panel.visible = not spk.is_empty()
	name_lbl.text = spk
	msg_rtl.text = body
	_typewriter_total = body.length()

	var spd: int = int(_config.get("text_speed", 75))
	if fast_skip or spd >= 100:
		_typewriter_chars = float(_typewriter_total)
		msg_rtl.visible_characters = -1
	else:
		_typewriter_chars = 0.0
		msg_rtl.visible_characters = 0

	_auto_timer = 0.0
	_skip_timer = 0.0

func _render_choices(choices: Array) -> void:
	for c in choice_vbox.get_children():
		choice_vbox.remove_child(c)
		c.queue_free()
	var sel_n := cache.get_parts_frame("sel_window.parts", 0, 2)
	var sel_h := cache.get_parts_frame("sel_window.parts", 1, 2)
	for ch in choices:
		var cval: int = int(ch.get("choice_val", 0))
		var label_txt: String = str(ch.get("label", ""))
		var btn := Button.new()
		btn.custom_minimum_size = Vector2(520, 56)
		btn.focus_mode = Control.FOCUS_NONE
		btn.mouse_filter = Control.MOUSE_FILTER_STOP
		var sb := StyleBoxFlat.new()
		sb.bg_color = Color(0.11, 0.07, 0.15, 0.92)
		sb.border_color = Color(0.84, 0.62, 0.72, 0.98)
		sb.set_border_width_all(2)
		sb.set_corner_radius_all(8)
		btn.add_theme_stylebox_override("normal", sb)
		var sbh := sb.duplicate() as StyleBoxFlat
		sbh.bg_color = Color(0.24, 0.13, 0.26, 0.96)
		btn.add_theme_stylebox_override("hover", sbh)
		btn.add_theme_font_size_override("font_size", 20)
		btn.text = label_txt
		if sel_n != null and sel_h != null:
			pass # 保持双语清晰排版无叠字
		btn.pressed.connect(func():
			audio.play_ui_ok()
			if engine.select_choice(cval):
				_pump_vm(false)
		)
		choice_vbox.add_child(btn)

func _render_tune_heroine_select(state: Dictionary) -> void:
	tune_heroine_box.visible = true
	tune_grid_box.visible = false
	tune_top_bar.visible = false
	tune_digit_tens.visible = false
	tune_digit_ones.visible = false
	for c in tune_heroine_box.get_children():
		tune_heroine_box.remove_child(c)
		c.queue_free()

	# 原版 GAME_SYS.EXE (0x41374F) 进入选人界面自动循环播放 選択.bgm
	audio.play_bgm("選択", true, 0.4)

	tune_bg_rect.texture = cache.get_parts_pattern_frame("character_sel_bg.parts", 0, 0)
	var rem_pts: int = int(state.get("tune_remaining_points", 0))
	var levels: Array = state.get("heroine_levels", [0, 0, 0])
	var dones: Array = state.get("heroine_done_counts", [0, 0, 0])
	var avails: Array = state.get("heroine_available_counts", [1, 1, 1])
	var any_avail := false
	for a in avails:
		if int(a) > 0:
			any_avail = true
			break
	tune_back_btn.visible = false
	tune_info_lbl.text = I18n.tr_key(_lang, "tune_select_heroine")
	tune_pts_right_lbl.text = I18n.tr_key(_lang, "tune_points") % rem_pts

	# 原版 GAME_SYS.EXE (0x4CC338) 与像素配准 (sad=0.00) 实证 1:1 精确坐标：
	# chara_sel_{lydia,hilda,eleanor}.parts 单帧 220x600 @ x=31, 290, 549, y=0（彻底消除双层重影）
	# 并对齐 0x4125C6..0x4125D7 / 0x413300 OP 阶段防重选锁：当前无可执行调律节点的角色压暗禁选
	var h_specs := [
		[0, "chara_sel_lydia.parts", "tab_rydia", 31],
		[1, "chara_sel_hilda.parts", "tab_hilda", 290],
		[2, "chara_sel_eleanor.parts", "tab_eleanor", 549],
	]
	for sp in h_specs:
		var hid: int = sp[0]
		var pfile: String = sp[1]
		var name_key: String = sp[2]
		var xpos: float = sp[3]
		var hname_str: String = I18n.tr_key(_lang, name_key)
		var done_cnt: int = int(dones[hid]) if hid < dones.size() else 0
		var lvl_val: int = int(levels[hid]) if hid < levels.size() else 0
		var avail_cnt: int = int(avails[hid]) if hid < avails.size() else 1
		var is_locked_heroine: bool = (avail_cnt <= 0 and any_avail)

		var btn := Button.new()
		btn.position = Vector2(xpos, 0)
		btn.size = Vector2(220, 536) # 底部留给 64px 纯不透明状态条，按钮区与原卡 1:1 对齐
		btn.flat = true
		btn.clip_contents = true
		btn.focus_mode = Control.FOCUS_NONE
		var tex_n := cache.get_parts_frame(pfile, 0, 2)
		var tex_h := cache.get_parts_frame(pfile, 1, 2)
		var tr := TextureRect.new()
		tr.position = Vector2.ZERO
		tr.size = Vector2(220, 600)
		tr.expand_mode = TextureRect.EXPAND_KEEP_SIZE
		tr.stretch_mode = TextureRect.STRETCH_KEEP
		tr.mouse_filter = Control.MOUSE_FILTER_IGNORE
		tr.texture = tex_n
		if is_locked_heroine:
			tr.modulate = Color(0.42, 0.38, 0.48, 1.0)
		btn.add_child(tr)

		# 紧凑角标放在原版大号 Lydia/Hilda/Eleanor 名字正下方、底栏正上方，防长名右端裁切
		var badge := PanelContainer.new()
		badge.position = Vector2(4, 492)
		badge.size = Vector2(212, 38)
		badge.mouse_filter = Control.MOUSE_FILTER_IGNORE
		var bsb := StyleBoxFlat.new()
		bsb.bg_color = Color(0.10, 0.08, 0.14, 0.96) if is_locked_heroine else Color(0.08, 0.05, 0.13, 0.96)
		bsb.border_color = Color(0.50, 0.44, 0.56, 0.88) if is_locked_heroine else Color(0.84, 0.62, 0.74, 0.95)
		bsb.set_border_width_all(1)
		bsb.set_corner_radius_all(6)
		bsb.content_margin_left = 4; bsb.content_margin_right = 4; bsb.content_margin_top = 2; bsb.content_margin_bottom = 2
		badge.add_theme_stylebox_override("panel", bsb)
		btn.add_child(badge)

		var blbl := Label.new()
		blbl.horizontal_alignment = HORIZONTAL_ALIGNMENT_CENTER
		blbl.vertical_alignment = VERTICAL_ALIGNMENT_CENTER
		blbl.add_theme_font_size_override("font_size", 12)
		blbl.add_theme_color_override("font_color", Color(0.76, 0.72, 0.82) if is_locked_heroine else Color(1.0, 0.95, 0.98))
		blbl.mouse_filter = Control.MOUSE_FILTER_IGNORE
		if is_locked_heroine:
			var done_key := "tune_heroine_done_all" if done_cnt >= 12 else "tune_heroine_done_stage"
			blbl.text = "%s · %s (%d/12)" % [hname_str, I18n.tr_key(_lang, done_key), done_cnt]
		else:
			blbl.text = "%s · Lv.%d (%d/12)" % [hname_str, lvl_val, done_cnt]
		badge.add_child(blbl)

		btn.mouse_entered.connect(func():
			if is_locked_heroine:
				tune_info_lbl.text = I18n.tr_key(_lang, "tune_heroine_locked_toast") % hname_str
				return
			if tex_h != null: tr.texture = tex_h
			bsb.border_color = Color(1.0, 0.84, 0.62, 1.0)
			tune_info_lbl.text = I18n.tr_key(_lang, "tune_select_heroine")
		)
		btn.mouse_exited.connect(func():
			if is_locked_heroine:
				return
			if tex_n != null: tr.texture = tex_n
			bsb.border_color = Color(0.84, 0.62, 0.74, 0.95)
		)
		btn.pressed.connect(func():
			if is_locked_heroine:
				var msg := I18n.tr_key(_lang, "tune_heroine_locked_toast") % hname_str
				tune_info_lbl.text = msg
				modals.show_toast(msg)
				return
			audio.play_ui_ok()
			# 对齐原版 GAME_SYS.EXE (0x413D10 / 0x413530) 选女主二次确认，防误选
			modals.show_confirm(I18n.tr_key(_lang, "tune_heroine_confirm") % hname_str, func():
				audio.play_ui_ok()
				_reset_auto_skip_state(true)
				if engine.select_tune_heroine(hid):
					_pump_vm(false)
			)
		)
		tune_heroine_box.add_child(btn)

func _render_tune_board(board: Dictionary) -> void:
	tune_heroine_box.visible = false
	tune_grid_box.visible = true
	# 绝不在左上角叠加压脸大框，也不在左下女主名牌上错位贴数字；全部信息收口在底部信息栏
	tune_top_bar.visible = false
	tune_digit_tens.visible = false
	tune_digit_ones.visible = false
	_selected_tune_node = -1
	for c in tune_grid_box.get_children():
		tune_grid_box.remove_child(c)
		c.queue_free()

	# 原版 GAME_SYS.EXE (0x413CCE) 进入 3x12 调律盘持续循环播放 選択.bgm
	audio.play_bgm("選択", true, 0.4)

	var hname: String = str(board.get("name_cn" if _lang == "zh" else "name_jp", ""))
	var pts: int = clampi(int(board.get("remaining_points", 0)), 0, 99)
	var lvl: int = int(board.get("current_level", 0))
	var done_cnt: int = int(board.get("completed_count", 0))

	tune_bg_rect.texture = cache.get_parts_pattern_frame(str(board.get("bg_parts", "")), 0, 0)
	tune_info_lbl.text = "%s  |  %s" % [I18n.tr_key(_lang, "tune_board_title") % hname, I18n.tr_key(_lang, "tune_level") % [lvl, done_cnt]]
	tune_pts_right_lbl.text = I18n.tr_key(_lang, "tune_points") % pts

	var nodes: Array = board.get("nodes", [])
	var avail_cnt := 0
	for nd in nodes:
		if str(nd.get("status", "Locked")) == "Available":
			avail_cnt += 1
	tune_back_btn.visible = (avail_cnt == 0)
	if avail_cnt == 0:
		tune_back_btn.text = I18n.tr_key(_lang, "tune_return_heroine")
		tune_info_lbl.text = I18n.tr_key(_lang, "tune_board_no_avail")

	for nd in nodes:
		var nidx: int = int(nd.get("idx", 0))
		var nx: float = float(nd.get("x", 280))
		var ny: float = float(nd.get("y", 40))
		var req_lv: int = int(nd.get("req_level", 0))
		var status_s: String = str(nd.get("status", "Locked"))
		var aps_file: String = str(nd.get("aps", ""))

		var btn := Button.new()
		btn.position = Vector2(nx, ny)
		btn.size = Vector2(150, 110)
		btn.flat = true
		btn.focus_mode = Control.FOCUS_NONE

		# 实证 APS 帧布局：0=可选常态, 1..3=悬停发光动画帧, 4=「調律完了」(Completed)
		var frame_idx := 0
		if status_s == "Completed":
			frame_idx = 4
		var tex_base := cache.get_parts_frame(aps_file, frame_idx, 5)
		var tex_hover := cache.get_parts_frame(aps_file, 2, 5)

		var tr := TextureRect.new()
		tr.position = Vector2.ZERO
		tr.size = Vector2(150, 110)
		tr.expand_mode = TextureRect.EXPAND_KEEP_SIZE
		tr.stretch_mode = TextureRect.STRETCH_KEEP
		tr.mouse_filter = Control.MOUSE_FILTER_IGNORE
		tr.texture = tex_base
		btn.add_child(tr)

		if status_s == "Locked":
			# 高不透明度暗紫面板完整遮蔽未解锁日文原图，彻底杜绝双层日/中叠字
			tr.modulate = Color(0.18, 0.14, 0.22, 0.10)
			var lock_cover := PanelContainer.new()
			lock_cover.position = Vector2(2, 2)
			lock_cover.size = Vector2(146, 106)
			lock_cover.mouse_filter = Control.MOUSE_FILTER_IGNORE
			var lsb := StyleBoxFlat.new()
			lsb.bg_color = Color(0.08, 0.06, 0.13, 0.92)
			lsb.border_color = Color(0.46, 0.38, 0.54, 0.85)
			lsb.set_border_width_all(1)
			lsb.set_corner_radius_all(5)
			lock_cover.add_theme_stylebox_override("panel", lsb)
			btn.add_child(lock_cover)

			var llbl := Label.new()
			llbl.horizontal_alignment = HORIZONTAL_ALIGNMENT_CENTER
			llbl.vertical_alignment = VERTICAL_ALIGNMENT_CENTER
			llbl.add_theme_font_size_override("font_size", 14)
			llbl.add_theme_color_override("font_color", Color(0.76, 0.72, 0.84))
			llbl.mouse_filter = Control.MOUSE_FILTER_IGNORE
			llbl.text = ("未解锁" if _lang == "zh" else "未開放") + ("\nLv.%d" % req_lv if req_lv > 0 else "")
			lock_cover.add_child(llbl)

		btn.mouse_entered.connect(func():
			if status_s == "Available" and tex_hover != null:
				tr.texture = tex_hover
			_update_tune_node_hint(nidx, status_s, req_lv)
		)
		btn.mouse_exited.connect(func():
			if status_s == "Available" and tex_base != null:
				tr.texture = tex_base
		)
		btn.pressed.connect(func():
			_update_tune_node_hint(nidx, status_s, req_lv)
			if status_s != "Available":
				return
			audio.play_ui_ok()
			# 4.7"/5.5" 触控二次确认防误点消耗调律点数
			modals.show_confirm(I18n.tr_key(_lang, "tune_confirm") % [hname, nidx + 1], func():
				audio.play_ui_ok()
				_reset_auto_skip_state(true)
				if engine.select_tune_node(nidx):
					_pump_vm(false)
			)
		)
		tune_grid_box.add_child(btn)

func _update_tune_node_hint(nidx: int, status_s: String, req_lv: int) -> void:
	_selected_tune_node = nidx
	if status_s == "Available":
		tune_info_lbl.text = "#%02d · %s" % [nidx + 1, I18n.tr_key(_lang, "tune_status_avail")]
	elif status_s == "Completed":
		tune_info_lbl.text = "#%02d · %s" % [nidx + 1, I18n.tr_key(_lang, "tune_status_done")]
	else:
		tune_info_lbl.text = "#%02d · %s" % [nidx + 1, I18n.tr_key(_lang, "tune_status_locked") % req_lv]

# ============================================================================
# OP 视频播放（播完/跳过立即置空 stream 释放解码缓冲）
# ============================================================================
func _start_movie_playback() -> void:
	if not FileAccess.file_exists(_op_ogv_path):
		engine.advance()
		_pump_vm(false)
		return
	var stream := VideoStreamTheora.new()
	stream.file = _op_ogv_path
	movie_player.stream = stream
	movie_layer.visible = true
	dialogue_ui.visible = false
	movie_player.play()

func _stop_movie_and_resume() -> void:
	if not movie_layer.visible:
		return
	movie_player.stop()
	movie_player.stream = null # 立刻释放 128s 视频解码内存缓冲
	movie_layer.visible = false
	engine.advance()
	_pump_vm(false)

# ============================================================================
# 输入处理（严格拦截 DEVICE_ID_EMULATION + 85ms 防抖 + Auto/Skip/隐框按下即停）
# ============================================================================
func _on_stage_gui_input(event: InputEvent) -> void:
	if modals.is_any_open() or title_ui.visible or tune_ui.visible or movie_layer.visible:
		return
	if event is InputEventMouseButton and event.device == InputEvent.DEVICE_ID_EMULATION:
		return

	# 移动端多点触控：双指轻点隐/显 UI；单指上滑呼履历
	if event is InputEventScreenTouch:
		if event.pressed:
			_touch_points[event.index] = event.position
			if _touch_points.size() == 2:
				_two_finger_armed = true
				_swipe_consumed = true
				return
			if _touch_points.size() == 1:
				_swipe_start_pos = event.position
				_swipe_consumed = false
				if _intercept_active_mode_on_press():
					return
		else:
			_touch_points.erase(event.index)
			if _two_finger_armed:
				if _touch_points.is_empty():
					_two_finger_armed = false
					_set_ui_hidden(not _ui_hidden)
				return
			if _consume_next_release:
				_consume_next_release = false
				return
			if _swipe_consumed:
				_swipe_consumed = false
				return
			_handle_primary_advance()
		return

	if event is InputEventScreenDrag:
		_touch_points[event.index] = event.position
		if _touch_points.size() == 1 and not _swipe_consumed:
			var dy: float = event.position.y - _swipe_start_pos.y
			if dy < -70.0:
				_swipe_consumed = true
				modals.open_modal("backlog")
		return

	# PC 键鼠点击与滚轮
	if event is InputEventMouseButton:
		if event.button_index == MOUSE_BUTTON_LEFT:
			if event.pressed:
				if _intercept_active_mode_on_press():
					return
				_handle_primary_advance()
			else:
				_consume_next_release = false
		elif event.button_index == MOUSE_BUTTON_RIGHT and event.pressed:
			if system_bar_panel.visible:
				system_bar_panel.visible = false
			else:
				_set_ui_hidden(not _ui_hidden)
		elif event.button_index == MOUSE_BUTTON_WHEEL_UP and event.pressed:
			modals.open_modal("backlog")
		elif event.button_index == MOUSE_BUTTON_WHEEL_DOWN and event.pressed:
			_handle_primary_advance()

func _unhandled_input(event: InputEvent) -> void:
	if event is InputEventMouseButton and event.device == InputEvent.DEVICE_ID_EMULATION:
		return
	if event is InputEventKey:
		if event.keycode == KEY_CTRL:
			if event.pressed:
				if not _ctrl_skip_suppressed:
					_ctrl_skip_held = true
			else:
				_ctrl_skip_held = false
				_ctrl_skip_suppressed = false
			return
		if not event.pressed or event.echo:
			return
		if event.keycode == KEY_ESCAPE:
			if modals.close_top_or_all():
				get_viewport().set_input_as_handled()
				return
			if movie_layer.visible:
				_stop_movie_and_resume()
				return
			if system_bar_panel.visible:
				system_bar_panel.visible = false
				return
			if tune_ui.visible:
				system_bar_panel.visible = true
				return
			if not title_ui.visible:
				_set_ui_hidden(not _ui_hidden)
			return
		if modals.is_any_open() or title_ui.visible:
			return
		if movie_layer.visible and (event.keycode == KEY_ENTER or event.keycode == KEY_SPACE):
			_stop_movie_and_resume()
			return
		if tune_ui.visible:
			match event.keycode:
				KEY_S: modals.open_modal("save")
				KEY_L: modals.open_modal("load")
				KEY_C: modals.open_modal("config")
				KEY_F1: _do_quick_save()
				KEY_F2: _ask_quick_load()
				KEY_P: _ask_sel_load()
			return
		match event.keycode:
			KEY_ENTER, KEY_SPACE, KEY_KP_ENTER:
				if not _intercept_active_mode_on_press():
					_handle_primary_advance()
			KEY_PAGEUP:
				modals.open_modal("backlog")
			KEY_PAGEDOWN:
				_handle_primary_advance()
			KEY_A:
				_toggle_auto()
			KEY_R:
				_replay_current_voice()
			KEY_S:
				modals.open_modal("save")
			KEY_L:
				modals.open_modal("load")
			KEY_C:
				modals.open_modal("config")
			KEY_F1:
				_do_quick_save()
			KEY_F2:
				_ask_quick_load()
			KEY_P:
				_ask_sel_load()
			KEY_X:
				_set_ui_hidden(not _ui_hidden)

## 强制清空全部 Auto/Skip/Ctrl 快进状态（窗口失焦、截屏、进出菜单、选调律女主等安全门禁）
func _reset_auto_skip_state(suppress_ctrl_until_release: bool = false) -> void:
	_auto_mode = false
	_skip_mode = false
	_ctrl_skip_held = false
	if suppress_ctrl_until_release and Input.is_key_pressed(KEY_CTRL):
		_ctrl_skip_suppressed = true
	else:
		_ctrl_skip_suppressed = false
	_refresh_mode_btn_visuals()

func _is_ctrl_skip_held() -> bool:
	if not DisplayServer.window_is_focused():
		_ctrl_skip_held = false
		return false
	var phys_down := Input.is_key_pressed(KEY_CTRL)
	if not phys_down:
		_ctrl_skip_held = false
		_ctrl_skip_suppressed = false
		return false
	if _ctrl_skip_suppressed:
		_ctrl_skip_held = false
		return false
	return _ctrl_skip_held or phys_down

## 红线：Auto / Skip / Ctrl快进 / 隐 UI 态按下瞬间即停并消费抬起事件，严禁误跳或停不下来
func _intercept_active_mode_on_press() -> bool:
	if _ui_hidden:
		_set_ui_hidden(false)
		_consume_next_release = true
		get_viewport().set_input_as_handled()
		return true
	if _auto_mode or _skip_mode or _ctrl_skip_held or _is_ctrl_skip_held():
		_reset_auto_skip_state(true)
		_consume_next_release = true
		get_viewport().set_input_as_handled()
		return true
	return false

func _handle_primary_advance() -> void:
	var now := Time.get_ticks_msec()
	if now - _last_tap_msec < TAP_DEBOUNCE_MS:
		return
	_last_tap_msec = now

	if system_bar_panel.visible:
		system_bar_panel.visible = false
		return
	if _wait_state_kind == "WaitingChoice" or _wait_state_kind == "WaitingTuneHeroine" or _wait_state_kind == "WaitingTuneNode":
		return
	if stage.is_animating():
		if bool(_config.get("skip_effect_on_key", true)):
			stage.finish_active_animations()
		return
	if _wait_state_kind == "WaitingTimer" or _wait_state_kind == "WaitingPartSprite":
		_wait_timer = 0.0
		engine.advance()
		_pump_vm(false)
		return
	if _wait_state_kind == "WaitingDialogue":
		if msg_rtl.visible_characters != -1 and msg_rtl.visible_characters < _typewriter_total:
			_typewriter_chars = float(_typewriter_total)
			msg_rtl.visible_characters = -1
			return
		engine.advance()
		_pump_vm(false)

func _on_stage_anim_done() -> void:
	if _wait_state_kind == "WaitingTransition" or _wait_state_kind == "WaitingScroll":
		engine.advance()
		_pump_vm(_is_skip_active())

func _process(delta: float) -> void:
	if modals.is_any_open() or title_ui.visible or movie_layer.visible:
		return

	# 1. 逐字打字机与 8 帧等待翻页动画
	if _wait_state_kind == "WaitingDialogue":
		if msg_rtl.visible_characters != -1 and msg_rtl.visible_characters < _typewriter_total:
			var spd := int(_config.get("text_speed", 75))
			var cps := lerpf(18.0, 120.0, float(spd) / 100.0)
			_typewriter_chars += cps * delta
			if int(_typewriter_chars) >= _typewriter_total:
				msg_rtl.visible_characters = -1
			else:
				msg_rtl.visible_characters = int(_typewriter_chars)
			msg_go_rect.visible = false
		else:
			if not _go_frames.is_empty():
				msg_go_rect.visible = dialogue_ui.visible
				_go_anim_time += delta * 10.0
				msg_go_rect.texture = _go_frames[int(_go_anim_time) % _go_frames.size()]

	# 2. Wait / PartSprite 计时器
	if (_wait_state_kind == "WaitingTimer" or _wait_state_kind == "WaitingPartSprite") and _wait_timer > 0.0:
		_wait_timer -= delta
		if _wait_timer <= 0.0:
			engine.advance()
			_pump_vm(_is_skip_active())
		return

	# 3. Skip 快进（遵守未读强制 Skip 配置；实时同步物理 Ctrl 状态防卡死）
	var ctrl_now := _is_ctrl_skip_held()
	if (_skip_mode or ctrl_now) and _wait_state_kind == "WaitingDialogue":
		var dlg = _last_state.get("dialogue", {})
		var is_read: bool = bool(dlg.get("is_read", false)) if typeof(dlg) == TYPE_DICTIONARY else false
		var force_unread: bool = bool(_config.get("force_skip_unread", false))
		if is_read or force_unread or ctrl_now:
			_skip_timer += delta
			if _skip_timer >= 0.05:
				_skip_timer = 0.0
				msg_rtl.visible_characters = -1
				engine.advance()
				_pump_vm(true)
			return
		else:
			_skip_mode = false
			_refresh_mode_btn_visuals()

	# 4. Auto 自动播放（遵守等待语音播完与速度滑块）
	if _auto_mode and _wait_state_kind == "WaitingDialogue" and msg_rtl.visible_characters == -1:
		var wait_voice: bool = bool(_config.get("auto_wait_voice", true))
		if wait_voice and audio.is_voice_playing():
			return
		var spd := int(_config.get("auto_speed", 50))
		var wait_sec := lerpf(3.2, 0.35, float(spd) / 100.0)
		_auto_timer += delta
		if _auto_timer >= wait_sec:
			_auto_timer = 0.0
			engine.advance()
			_pump_vm(false)

func _is_skip_active() -> bool:
	return _skip_mode or _is_ctrl_skip_held()

func _refresh_mode_btn_visuals() -> void:
	for key in _bottom_btn_visuals:
		var k_str: String = str(key)
		var info: Dictionary = _bottom_btn_visuals[key]
		var rect: TextureRect = info["rect"]
		var cap_bg: PanelContainer = info["cap_bg"]
		var active: bool = (k_str == "auto" and _auto_mode) or (k_str == "skip" and _skip_mode)
		rect.texture = info["tex_h"] if (active and info["tex_h"] != null) else info["tex_n"]
		var sb := cap_bg.get_theme_stylebox("panel") as StyleBoxFlat
		if sb != null:
			if active:
				sb.bg_color = Color(0.56, 0.22, 0.42, 0.96)
				sb.border_color = Color(1.0, 0.82, 0.90, 1.0)
			else:
				sb.bg_color = Color(0.06, 0.03, 0.10, 0.88)
				sb.border_color = Color(0.62, 0.45, 0.56, 0.72)

# ============================================================================
# 快捷操作、模态互斥 + CGW 菜单遮罩、配置、双语热切与原子存档
# ============================================================================
func _on_modal_opened() -> void:
	# 任意模态打开瞬间：冻结 Auto/Skip/Ctrl + 启用后台 H-CG 的 CGW 白雾遮罩防穿帮
	_reset_auto_skip_state(true)
	system_bar_panel.visible = false
	if engine.set_cgw_shield(true):
		_refresh_stage_only()

func _on_modal_closed() -> void:
	# 模态关闭恢复原画；若从标题页退出音乐鉴赏，恢复标题曲 タイトル.bgm
	if modals.last_closed_modal == "music" and _wait_state_kind == "AtTitle":
		audio.play_bgm("タイトル", true, 0.3)
	if engine.set_cgw_shield(false):
		_refresh_stage_only()

func _refresh_stage_only() -> void:
	var raw_json: String = engine.get_state_json()
	var parsed = JSON.parse_string(raw_json)
	if typeof(parsed) == TYPE_DICTIONARY and bool(parsed.get("ok", false)):
		stage.apply_stage(parsed.get("stage", {}))

func _set_ui_hidden(hidden: bool) -> void:
	if tune_ui.visible:
		_ui_hidden = false
		top_corner_bar.visible = true
		return
	_ui_hidden = hidden
	if _wait_state_kind == "WaitingDialogue":
		dialogue_ui.visible = not hidden
	top_corner_bar.visible = not hidden and not title_ui.visible
	if hidden:
		system_bar_panel.visible = false

func _toggle_auto() -> void:
	_auto_mode = not _auto_mode
	if _auto_mode:
		_skip_mode = false
	_refresh_mode_btn_visuals()

func _toggle_skip() -> void:
	_skip_mode = not _skip_mode
	if _skip_mode:
		_auto_mode = false
	_refresh_mode_btn_visuals()

func _replay_current_voice() -> void:
	if not _last_voice_name.is_empty():
		audio.play_voice(_last_voice_name)

func _local_timestamp() -> String:
	# utc=false 叠加设备本地时区
	var dt := Time.get_datetime_dict_from_system(false)
	return "%04d-%02d-%02d %02d:%02d:%02d" % [dt.year, dt.month, dt.day, dt.hour, dt.minute, dt.second]

func _on_request_save_slot(slot: int) -> void:
	# 先离屏捕获纯净舞台缩略图（零弹窗套娃、零黑闪）
	var thumb_png := await stage.capture_clean_thumbnail_png()
	if engine.save_slot(slot, _local_timestamp(), thumb_png):
		modals.show_toast(I18n.tr_key(_lang, "toast_saved") % slot)
		modals.open_modal("save")

func _on_request_load_slot(slot: int) -> void:
	if engine.load_slot(slot):
		_reset_auto_skip_state(true)
		stage.reset_overlays()
		_ui_hidden = false
		modals.close_all()
		title_ui.visible = false
		modals.show_toast(I18n.tr_key(_lang, "toast_loaded") % slot)
		await _refresh_from_current_state()

func _do_quick_save() -> void:
	if _is_recollection:
		modals.show_toast(I18n.tr_key(_lang, "toast_reco_no_save"))
		return
	if engine.quick_save(_local_timestamp()):
		audio.play_se(1, "qsave", false)
		modals.show_toast(I18n.tr_key(_lang, "toast_qsaved"))

func _ask_quick_load() -> void:
	if not engine.has_quick_save():
		modals.show_toast(I18n.tr_key(_lang, "toast_no_qsave"))
		return
	modals.show_confirm(I18n.tr_key(_lang, "confirm_qload"), func():
		if engine.quick_load():
			audio.play_se(1, "qload", false)
			_reset_auto_skip_state(true)
			stage.reset_overlays()
			_ui_hidden = false
			title_ui.visible = false
			modals.close_all()
			modals.show_toast(I18n.tr_key(_lang, "toast_qloaded"))
			_refresh_from_current_state()
	)

func _ask_sel_load() -> void:
	if not engine.has_sel_save():
		modals.show_toast(I18n.tr_key(_lang, "toast_no_selsave"))
		return
	modals.show_confirm(I18n.tr_key(_lang, "confirm_backsel"), func():
		if engine.sel_load():
			_reset_auto_skip_state(true)
			stage.reset_overlays()
			_ui_hidden = false
			title_ui.visible = false
			modals.close_all()
			modals.show_toast(I18n.tr_key(_lang, "toast_backsel_ok"))
			_refresh_from_current_state()
	)

func _ask_return_title() -> void:
	modals.show_confirm(I18n.tr_key(_lang, "confirm_title"), func():
		modals.close_all()
		_enter_title()
	)

func _ask_exit_game() -> void:
	modals.show_confirm(I18n.tr_key(_lang, "confirm_exit"), func():
		get_tree().quit()
	)

func _toggle_language_quick() -> void:
	var next_lang := "ja" if _lang == "zh" else "zh"
	_on_language_changed(next_lang)

func _on_language_changed(new_lang: String) -> void:
	engine.set_language(new_lang)
	_reload_config_and_lang()
	# 即时重排当前对白、分支选项与履历，零重载
	await _refresh_from_current_state()

func _on_config_changed(cfg: Dictionary) -> void:
	# 严禁修改窗口尺寸，仅持久化配置并实时刷新音频总线
	engine.set_config_json(JSON.stringify(cfg))
	_config = cfg
	audio.apply_config(_config)

func _on_unlock_all() -> void:
	if engine.unlock_all_gallery():
		modals.show_toast(I18n.tr_key(_lang, "toast_unlocked_all"))

func _reload_config_and_lang() -> void:
	_lang = str(engine.get_language())
	var raw = JSON.parse_string(engine.get_config_json())
	if typeof(raw) == TYPE_DICTIONARY:
		_config = raw
	audio.apply_config(_config)
	modals.set_language(_lang)
	_refresh_static_ui_labels()

func _refresh_static_ui_labels() -> void:
	if title_lang_btn != null:
		title_lang_btn.text = I18n.tr_key(_lang, "lang_btn")
	if lang_corner_btn != null:
		var l1 := lang_corner_btn.find_child("PillLbl", true, false) as Label
		if l1 != null: l1.text = I18n.tr_key(_lang, "lang_name")
	if menu_corner_btn != null:
		var l2 := menu_corner_btn.find_child("PillLbl", true, false) as Label
		if l2 != null: l2.text = I18n.tr_key(_lang, "sys_menu")

	var cap_map := {
		"voice": "btn_voice", "skip": "btn_skip", "qsave": "btn_qsave",
		"qload": "btn_qload", "back": "btn_back", "auto": "btn_auto"
	}
	for k in bottom_bar_btns:
		var b: Button = bottom_bar_btns[k]
		var cl := b.find_child("Cap", true, false) as Label
		if cl != null:
			cl.text = I18n.tr_key(_lang, cap_map[k])

	for k in sys_btns:
		(sys_btns[k] as Button).text = I18n.tr_key(_lang, k)
