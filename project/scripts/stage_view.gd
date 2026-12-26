extends Control
## 核心舞台渲染器（800x600 固定槽位池、ImageTexture.update() 复用、
## SubViewport(UPDATE_ONCE)+frame_post_draw 遮罩转场、delta 浮点平滑长图卷动、离屏纯净缩略图）

const AssetCache = preload("res://scripts/asset_cache.gd")

signal transition_finished
signal scroll_finished

const VIEW_W := 800
const VIEW_H := 600

var engine: Object
var cache: AssetCache

# 震动父节点（隔离 Op22/Op68 全屏震动与 Op59 长图卷动偏移）
var shake_parent: Control
var stage_root: Control
var back_color_rect: ColorRect
var bg_cg_rect: TextureRect
var sp_rects: Array[TextureRect] = [] # [0]=中(0,0), [1]=左(-200,0), [2]=右(+200,0)
var part_rects: Array[TextureRect] = [] # [0..2] 独立部件槽
var long_shake_top: ColorRect
var long_shake_bot: ColorRect

var flash_overlay: ColorRect
var fade_overlay: ColorRect
var transition_overlay: TextureRect
var debug_slot_overlay: Control

# 离屏纯净捕获 SubViewport（仅用于 Op16 转场旧帧 GPU ViewportTexture 与 存档纯净缩略图）
var capture_vp: SubViewport
var cap_back: ColorRect
var cap_bg: TextureRect
var cap_sps: Array[TextureRect] = []
var cap_parts: Array[TextureRect] = []

# 复用的 GPU ImageTexture 槽位（避免频繁创建销毁引发显存碎片）
var _bg_cg_tex: ImageTexture = null
var _sp_texs: Array[ImageTexture] = [null, null, null]
var _mask_tex: ImageTexture = null
var _last_bg_key: String = ""
var _last_sp_keys: Array[String] = ["", "", ""]

var _mask_shader: Shader
var _mul_shader: Shader
var _trans_mat: ShaderMaterial

# 转场 / 卷动 / 震动 / 闪光动画状态
var _trans_active: bool = false
var _trans_elapsed: float = 0.0
var _trans_duration: float = 0.5

var _fade_active: bool = false
var _fade_elapsed: float = 0.0
var _fade_duration: float = 0.5
var _fade_from: float = 0.0
var _fade_to: float = 0.0

var _scroll_active: bool = false
var _scroll_pos: Vector2 = Vector2.ZERO
var _scroll_target: Vector2 = Vector2.ZERO
var _scroll_vel: Vector2 = Vector2.ZERO

var _shake_timer: float = 0.0
var _long_shake: bool = false
var _sp_shake: Array[bool] = [false, false, false]
var _shake_phase: float = 0.0

var _flash_timer: float = 0.0
var _flash_duration: float = 0.25

var _current_stage: Dictionary = {}

func setup(p_engine: Object, p_cache: AssetCache, inspect_slot: bool = false) -> void:
	engine = p_engine
	cache = p_cache
	position = Vector2.ZERO
	size = Vector2(VIEW_W, VIEW_H)
	clip_contents = true
	mouse_filter = Control.MOUSE_FILTER_IGNORE

	_mask_shader = load("res://shaders/mask_transition.gdshader")
	_mul_shader = load("res://shaders/color_multiply.gdshader")

	# 1. 离屏纯净捕获 SubViewport（800x600，禁用 MSAA，UPDATE_DISABLED 待命 0 开销）
	capture_vp = SubViewport.new()
	capture_vp.size = Vector2i(VIEW_W, VIEW_H)
	capture_vp.msaa_2d = Viewport.MSAA_DISABLED
	capture_vp.transparent_bg = false
	capture_vp.render_target_clear_mode = SubViewport.CLEAR_MODE_ONCE
	capture_vp.render_target_update_mode = SubViewport.UPDATE_DISABLED
	add_child(capture_vp)

	var cap_root := Control.new()
	cap_root.size = Vector2(VIEW_W, VIEW_H)
	cap_root.clip_contents = true
	capture_vp.add_child(cap_root)

	cap_back = _make_color_rect(Color.BLACK, Vector2(VIEW_W, VIEW_H))
	cap_root.add_child(cap_back)
	cap_bg = _make_stage_rect(true)
	cap_root.add_child(cap_bg)
	for i in 3:
		var sr := _make_stage_rect(true)
		sr.position = _sp_slot_pos(i)
		cap_root.add_child(sr)
		cap_sps.append(sr)
	for i in 3:
		var pr := _make_stage_rect(false)
		cap_root.add_child(pr)
		cap_parts.append(pr)

	# 2. 主舞台固定槽位池（严格零动态 add_child）
	shake_parent = Control.new()
	shake_parent.position = Vector2.ZERO
	shake_parent.size = Vector2(VIEW_W, VIEW_H)
	shake_parent.mouse_filter = Control.MOUSE_FILTER_IGNORE
	add_child(shake_parent)

	stage_root = Control.new()
	stage_root.position = Vector2.ZERO
	stage_root.size = Vector2(VIEW_W, VIEW_H)
	stage_root.clip_contents = true
	stage_root.z_index = 0
	stage_root.mouse_filter = Control.MOUSE_FILTER_IGNORE
	shake_parent.add_child(stage_root)

	back_color_rect = _make_color_rect(Color.BLACK, Vector2(VIEW_W, VIEW_H))
	stage_root.add_child(back_color_rect)

	bg_cg_rect = _make_stage_rect(true)
	bg_cg_rect.texture_filter = CanvasItem.TEXTURE_FILTER_LINEAR
	bg_cg_rect.texture_repeat = CanvasItem.TEXTURE_REPEAT_DISABLED
	stage_root.add_child(bg_cg_rect)

	for i in 3:
		var sp := _make_stage_rect(true)
		sp.position = _sp_slot_pos(i)
		sp.size = Vector2(VIEW_W, VIEW_H)
		stage_root.add_child(sp)
		sp_rects.append(sp)

	for i in 3:
		var pt := _make_stage_rect(false)
		pt.z_index = 5
		stage_root.add_child(pt)
		part_rects.append(pt)

	# Op68 持续震动上下 10px 遮幅黑边
	long_shake_top = _make_color_rect(Color.BLACK, Vector2(VIEW_W, 10))
	long_shake_top.visible = false
	long_shake_top.z_index = 9
	add_child(long_shake_top)

	long_shake_bot = _make_color_rect(Color.BLACK, Vector2(VIEW_W, 10))
	long_shake_bot.position = Vector2(0, VIEW_H - 10)
	long_shake_bot.visible = false
	long_shake_bot.z_index = 9
	add_child(long_shake_bot)

	# 3. 闪光 (Z=10)、黑白淡入淡出 (Z=11)、遮罩转场覆盖层 (Z=12)
	flash_overlay = _make_color_rect(Color(1, 1, 1, 0), Vector2(VIEW_W, VIEW_H))
	flash_overlay.visible = false
	flash_overlay.z_index = 10
	add_child(flash_overlay)

	fade_overlay = _make_color_rect(Color(0, 0, 0, 0), Vector2(VIEW_W, VIEW_H))
	fade_overlay.visible = false
	fade_overlay.z_index = 11
	add_child(fade_overlay)

	transition_overlay = TextureRect.new()
	transition_overlay.position = Vector2.ZERO
	transition_overlay.size = Vector2(VIEW_W, VIEW_H)
	transition_overlay.pivot_offset = Vector2.ZERO
	transition_overlay.scale = Vector2.ONE
	transition_overlay.expand_mode = TextureRect.EXPAND_IGNORE_SIZE
	transition_overlay.stretch_mode = TextureRect.STRETCH_SCALE
	transition_overlay.mouse_filter = Control.MOUSE_FILTER_IGNORE
	transition_overlay.z_index = 12
	transition_overlay.visible = false
	_trans_mat = ShaderMaterial.new()
	_trans_mat.shader = _mask_shader
	transition_overlay.material = _trans_mat
	add_child(transition_overlay)

	# 调试槽位框 (--inspect-slot)
	if inspect_slot:
		_build_debug_slot_overlay()

func _make_color_rect(col: Color, sz: Vector2) -> ColorRect:
	var r := ColorRect.new()
	r.color = col
	r.position = Vector2.ZERO
	r.size = sz
	r.mouse_filter = Control.MOUSE_FILTER_IGNORE
	return r

func _make_stage_rect(with_mul_shader: bool) -> TextureRect:
	var r := TextureRect.new()
	r.position = Vector2.ZERO
	r.pivot_offset = Vector2.ZERO
	r.scale = Vector2.ONE
	r.expand_mode = TextureRect.EXPAND_KEEP_SIZE
	r.stretch_mode = TextureRect.STRETCH_KEEP
	r.mouse_filter = Control.MOUSE_FILTER_IGNORE
	r.visible = false
	if with_mul_shader:
		var mat := ShaderMaterial.new()
		mat.shader = _mul_shader
		mat.set_shader_parameter("tint_color", Vector3(1.0, 1.0, 1.0))
		r.material = mat
	return r

func _sp_slot_pos(slot_idx: int) -> Vector2:
	# 原版实证：800x600 底图，y=0；中槽 x=400-400=0，左槽 x=200-400=-200，右槽 x=600-400=+200
	match slot_idx:
		1:
			return Vector2(-200.0, 0.0)
		2:
			return Vector2(200.0, 0.0)
		_:
			return Vector2(0.0, 0.0)

func _build_debug_slot_overlay() -> void:
	debug_slot_overlay = Control.new()
	debug_slot_overlay.size = Vector2(VIEW_W, VIEW_H)
	debug_slot_overlay.z_index = 15
	debug_slot_overlay.mouse_filter = Control.MOUSE_FILTER_IGNORE
	add_child(debug_slot_overlay)
	for pair in [["L(200)", 200.0, Color.CYAN], ["C(400)", 400.0, Color.YELLOW], ["R(600)", 600.0, Color.MAGENTA]]:
		var line := ColorRect.new()
		line.position = Vector2(pair[1], 0)
		line.size = Vector2(2, VIEW_H)
		line.color = pair[2]
		line.mouse_filter = Control.MOUSE_FILTER_IGNORE
		debug_slot_overlay.add_child(line)

## 将当前主舞台状态同步至离屏 SubViewport 并触发 UPDATE_ONCE（必等 frame_post_draw）
func _sync_and_capture_stage() -> void:
	cap_back.color = back_color_rect.color
	cap_bg.texture = bg_cg_rect.texture
	cap_bg.visible = bg_cg_rect.visible
	cap_bg.position = bg_cg_rect.position
	cap_bg.size = bg_cg_rect.size
	_copy_tint(bg_cg_rect, cap_bg)

	for i in 3:
		cap_sps[i].texture = sp_rects[i].texture
		cap_sps[i].visible = sp_rects[i].visible
		cap_sps[i].position = _sp_slot_pos(i)
		_copy_tint(sp_rects[i], cap_sps[i])

	for i in 3:
		cap_parts[i].texture = part_rects[i].texture
		cap_parts[i].visible = part_rects[i].visible
		cap_parts[i].position = part_rects[i].position

	capture_vp.render_target_update_mode = SubViewport.UPDATE_ONCE
	await RenderingServer.frame_post_draw

func _copy_tint(src: TextureRect, dst: TextureRect) -> void:
	if src.material is ShaderMaterial and dst.material is ShaderMaterial:
		var tc = (src.material as ShaderMaterial).get_shader_parameter("tint_color")
		(dst.material as ShaderMaterial).set_shader_parameter("tint_color", tc)

## 捕获当前纯净舞台 200x150 PNG 缩略图（零弹窗套娃、零主 UI 黑闪）
func capture_clean_thumbnail_png() -> PackedByteArray:
	await _sync_and_capture_stage()
	var img := capture_vp.get_texture().get_image()
	if img == null or img.is_empty():
		return PackedByteArray()
	img.resize(200, 150, Image.INTERPOLATE_BILINEAR)
	return img.save_png_to_buffer()

## 同步 Rust VM 舞台快照至固定槽位池
func apply_stage(stage: Dictionary) -> void:
	_current_stage = stage
	var bc: Array = stage.get("back_color", [0, 0, 0])
	back_color_rect.color = Color(float(bc[0]) / 255.0, float(bc[1]) / 255.0, float(bc[2]) / 255.0, 1.0)

	# 1. 背景 / 事件 CG（含菜单 CGW 白雾内存合图替换）
	var bg_name = stage.get("bg_name", null)
	var cg_name = stage.get("cg_name", null)
	var cgw_shield: bool = bool(stage.get("cgw_shield_active", false))

	if cg_name != null and not str(cg_name).is_empty():
		var key := ("cgw:" if cgw_shield else "cg:") + str(cg_name)
		if key != _last_bg_key:
			var d: Dictionary = engine.get_cg_image(str(cg_name), cgw_shield)
			_bg_cg_tex = AssetCache.upload_reuse(_bg_cg_tex, d)
			_last_bg_key = key
		bg_cg_rect.texture = _bg_cg_tex
		bg_cg_rect.visible = _bg_cg_tex != null
		if _bg_cg_tex != null:
			bg_cg_rect.size = Vector2(_bg_cg_tex.get_width(), _bg_cg_tex.get_height())
		_apply_filter(bg_cg_rect, stage.get("color_filter_cg", null))
	elif bg_name != null and not str(bg_name).is_empty():
		var key := "bg:" + str(bg_name)
		if key != _last_bg_key:
			var d: Dictionary = engine.get_bg_image(str(bg_name))
			_bg_cg_tex = AssetCache.upload_reuse(_bg_cg_tex, d)
			_last_bg_key = key
		bg_cg_rect.texture = _bg_cg_tex
		bg_cg_rect.visible = _bg_cg_tex != null
		if _bg_cg_tex != null:
			bg_cg_rect.size = Vector2(_bg_cg_tex.get_width(), _bg_cg_tex.get_height())
		_apply_filter(bg_cg_rect, stage.get("color_filter_bg", null))
	else:
		_last_bg_key = ""
		bg_cg_rect.visible = false

	# 若未处于实时卷动中，同步静态偏移（Op5A / 重置）
	if not _scroll_active:
		var off: Array = stage.get("bg_offset", [0, 0])
		bg_cg_rect.position = Vector2(float(off[0]), float(off[1]))

	# 2. 固定 3 槽立绘（Rust 已内存合图底图+面部差分，直接复用到 ImageTexture）
	var sp_slots: Array = stage.get("sp_slots", [null, null, null])
	var sp_filters: Array = stage.get("color_filter_sp", [null, null, null])
	for i in 3:
		var code = sp_slots[i] if i < sp_slots.size() else null
		if code != null and not str(code).is_empty():
			var c_str := str(code)
			if c_str != _last_sp_keys[i]:
				var d: Dictionary = engine.get_sp_image(c_str)
				_sp_texs[i] = AssetCache.upload_reuse(_sp_texs[i], d)
				_last_sp_keys[i] = c_str
			sp_rects[i].texture = _sp_texs[i]
			sp_rects[i].visible = _sp_texs[i] != null
			sp_rects[i].position = _sp_slot_pos(i)
			_apply_filter(sp_rects[i], sp_filters[i] if i < sp_filters.size() else null)
		else:
			_last_sp_keys[i] = ""
			sp_rects[i].visible = false

	# 3. 固定 3 槽独立部件精灵（Op62: 如 point_get_06/08.aps @ (250, 238)）
	var p_slots: Array = stage.get("part_sprites", [null, null, null])
	for i in 3:
		var ps = p_slots[i] if i < p_slots.size() else null
		if typeof(ps) == TYPE_DICTIONARY:
			var pname: String = str(ps.get("name", ""))
			var pext: String = str(ps.get("ext", ""))
			var tex: Texture2D = null
			if pext.to_lower() == "aps" or pname.to_lower().begins_with("parts"):
				tex = cache.get_parts_pattern_frame(pname, 0, 0)
			elif pext.to_lower() == "bg_":
				var d: Dictionary = engine.get_bg_image(pname)
				var img := AssetCache.dict_to_image(d)
				if img != null:
					tex = ImageTexture.create_from_image(img)
			elif pext.to_lower() == "sp_":
				var d: Dictionary = engine.get_sp_image(pname)
				var img := AssetCache.dict_to_image(d)
				if img != null:
					tex = ImageTexture.create_from_image(img)
			part_rects[i].texture = tex
			part_rects[i].position = Vector2(float(ps.get("x", 0)), float(ps.get("y", 0)))
			part_rects[i].visible = tex != null
		else:
			part_rects[i].visible = false

	# 4. 持续震动与立绘抖动状态
	_long_shake = bool(stage.get("long_shake", false))
	long_shake_top.visible = _long_shake
	long_shake_bot.visible = _long_shake
	var sps: Array = stage.get("sp_shake", [false, false, false])
	for i in 3:
		_sp_shake[i] = bool(sps[i]) if i < sps.size() else false
		if not _sp_shake[i]:
			sp_rects[i].position = _sp_slot_pos(i)
	if not _long_shake and _shake_timer <= 0.0:
		shake_parent.position = Vector2.ZERO

func _apply_filter(rect: TextureRect, filter_val) -> void:
	if not (rect.material is ShaderMaterial):
		return
	var mat := rect.material as ShaderMaterial
	if typeof(filter_val) == TYPE_ARRAY and filter_val.size() >= 3:
		mat.set_shader_parameter(
			"tint_color",
			Vector3(float(filter_val[0]) / 255.0, float(filter_val[1]) / 255.0, float(filter_val[2]) / 255.0)
		)
	else:
		mat.set_shader_parameter("tint_color", Vector3(1.0, 1.0, 1.0))

## 执行 Op16 预约-提交转场（严格先等待 SubViewport frame_post_draw 抓旧帧，再切新舞台）
func run_transition(new_stage: Dictionary, spec: Dictionary) -> void:
	var dur_ms: int = int(spec.get("duration_ms", 0))
	var trans_type: int = int(spec.get("trans_type", 4))
	var mask_name = spec.get("mask_name", null)

	if dur_ms <= 0:
		_trans_active = false
		transition_overlay.visible = false
		apply_stage(new_stage)
		return

	# 第一步：锁住旧画面 GPU ViewportTexture（等待 frame_post_draw，彻底杜绝抓到黑屏或新帧）
	await _sync_and_capture_stage()
	transition_overlay.texture = capture_vp.get_texture()

	var use_mask := (trans_type == 5 and mask_name != null and not str(mask_name).is_empty())
	if use_mask:
		var md: Dictionary = engine.get_mask_image(str(mask_name))
		_mask_tex = AssetCache.upload_reuse(_mask_tex, md)
		if _mask_tex != null:
			_trans_mat.set_shader_parameter("mask_tex", _mask_tex)
			_trans_mat.set_shader_parameter("use_mask", true)
		else:
			_trans_mat.set_shader_parameter("use_mask", false)
	else:
		_trans_mat.set_shader_parameter("use_mask", false)

	_trans_mat.set_shader_parameter("progress", 0.0)
	transition_overlay.visible = true

	# 第二步：立刻将后台舞台切换为新画面（由顶层旧画面遮罩渐隐露出）
	apply_stage(new_stage)

	_trans_elapsed = 0.0
	_trans_duration = maxf(float(dur_ms) / 1000.0, 0.05)
	_trans_active = true

func run_fade(color: Color, fade_to_opaque: bool, duration_ms: int) -> void:
	if duration_ms <= 0:
		fade_overlay.color = Color(color.r, color.g, color.b, 1.0 if fade_to_opaque else 0.0)
		fade_overlay.visible = fade_to_opaque
		_fade_active = false
		return
	fade_overlay.color = Color(color.r, color.g, color.b, 0.0 if fade_to_opaque else 1.0)
	fade_overlay.visible = true
	_fade_from = 0.0 if fade_to_opaque else 1.0
	_fade_to = 1.0 if fade_to_opaque else 0.0
	_fade_elapsed = 0.0
	_fade_duration = maxf(float(duration_ms) / 1000.0, 0.05)
	_fade_active = true

func trigger_flash(r: int, g: int, b: int) -> void:
	flash_overlay.color = Color(float(r) / 255.0, float(g) / 255.0, float(b) / 255.0, 0.9)
	flash_overlay.visible = true
	_flash_duration = 0.28
	_flash_timer = _flash_duration

func trigger_shake() -> void:
	_shake_timer = 0.36

## 启动 Op59 竖向/水平长图 delta 浮点平滑卷动（不取整、Linear + clamp_to_edge）
func start_scroll(req: Dictionary) -> void:
	var dir_v: int = int(req.get("dir", 0))
	var x0: float = float(req.get("x0", 0))
	var y0: float = float(req.get("y0", 0))
	var dist: float = float(req.get("dist", 0))
	var speed_px_per_frame: float = maxf(absf(float(req.get("speed", 2))), 0.5)
	# 原版基准 60fps 换算为 px/s，用浮点 delta 驱动防卡顿/跳帧
	var px_per_sec: float = speed_px_per_frame * 60.0

	_scroll_pos = Vector2(x0, y0)
	bg_cg_rect.position = _scroll_pos

	if y0 < 0.0 and dist > 0.0 and (dir_v == 0 or dir_v == 1):
		_scroll_target = Vector2(x0, minf(y0 + dist, 0.0))
	else:
		match dir_v:
			0: _scroll_target = Vector2(x0, y0 - dist)
			1: _scroll_target = Vector2(x0, y0 + dist)
			2: _scroll_target = Vector2(x0 - dist, y0)
			3: _scroll_target = Vector2(x0 + dist, y0)
			_: _scroll_target = _scroll_pos

	var delta_vec := _scroll_target - _scroll_pos
	if delta_vec.length() < 0.5:
		_scroll_active = false
		bg_cg_rect.position = _scroll_target
		scroll_finished.emit()
		return
	_scroll_vel = delta_vec.normalized() * px_per_sec
	_scroll_active = true

func finish_active_animations() -> void:
	# 先快照并清状态再发信号，防止信号回调同步启动的下一段动画（如 Transition -> ScrollBg）被连锁误杀
	var had_trans := _trans_active
	var had_fade := _fade_active
	var had_scroll := _scroll_active
	if had_trans:
		_trans_active = false
		transition_overlay.visible = false
	if had_fade:
		_fade_active = false
		fade_overlay.color.a = _fade_to
		fade_overlay.visible = _fade_to > 0.01
	if had_scroll:
		_scroll_active = false
		bg_cg_rect.position = _scroll_target

	if had_trans or had_fade:
		transition_finished.emit()
	if had_scroll:
		scroll_finished.emit()

func is_animating() -> bool:
	return _trans_active or _fade_active or _scroll_active

## 读档 / 新游戏 / 回想 / 返回标题时立即清净残余淡入淡出、转场、闪屏与震动遮罩（防读档黑屏）
func reset_overlays() -> void:
	_trans_active = false
	_fade_active = false
	_scroll_active = false
	_flash_timer = 0.0
	_shake_timer = 0.0
	_long_shake = false
	transition_overlay.visible = false
	fade_overlay.visible = false
	fade_overlay.color = Color(0, 0, 0, 0)
	flash_overlay.visible = false
	shake_parent.position = Vector2.ZERO

func _process(delta: float) -> void:
	if _trans_active:
		_trans_elapsed += delta
		var p := clampf(_trans_elapsed / _trans_duration, 0.0, 1.0)
		_trans_mat.set_shader_parameter("progress", p)
		if p >= 1.0:
			_trans_active = false
			transition_overlay.visible = false
			transition_finished.emit()

	if _fade_active:
		_fade_elapsed += delta
		var p := clampf(_fade_elapsed / _fade_duration, 0.0, 1.0)
		fade_overlay.color.a = lerpf(_fade_from, _fade_to, p)
		if p >= 1.0:
			_fade_active = false
			fade_overlay.visible = _fade_to > 0.01
			transition_finished.emit()

	if _scroll_active:
		var step := _scroll_vel * delta
		var remain := _scroll_target - _scroll_pos
		if step.length() >= remain.length():
			_scroll_pos = _scroll_target
			bg_cg_rect.position = _scroll_pos
			_scroll_active = false
			scroll_finished.emit()
		else:
			_scroll_pos += step
			bg_cg_rect.position = _scroll_pos

	if _flash_timer > 0.0:
		_flash_timer = maxf(0.0, _flash_timer - delta)
		flash_overlay.color.a = (_flash_timer / _flash_duration) * 0.9
		if _flash_timer <= 0.0:
			flash_overlay.visible = false

	_shake_phase += delta * 48.0
	if _shake_timer > 0.0 or _long_shake:
		if _shake_timer > 0.0:
			_shake_timer = maxf(0.0, _shake_timer - delta)
		var amp := 8.0 if _shake_timer > 0.0 else 4.0
		shake_parent.position = Vector2(sin(_shake_phase) * amp, cos(_shake_phase * 1.3) * amp)
		if _shake_timer <= 0.0 and not _long_shake:
			shake_parent.position = Vector2.ZERO

	for i in 3:
		if _sp_shake[i] and sp_rects[i].visible:
			sp_rects[i].position = _sp_slot_pos(i) + Vector2(sin(_shake_phase * 1.4 + i) * 5.0, 0.0)
