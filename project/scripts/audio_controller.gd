extends Node
## 五总线原生 Ogg Vorbis 音频控制器（零转码直读 .tnhpak，支持淡入、UI 确认音与切后台无缝挂起/续播）

var engine: Object
var bgm_player: AudioStreamPlayer
var se_loop_player: AudioStreamPlayer
var se_oneshot_1: AudioStreamPlayer
var se_oneshot_2: AudioStreamPlayer
var ui_se_player: AudioStreamPlayer
var voice_player: AudioStreamPlayer

var current_bgm_name: String = ""
var current_bgm_loop: bool = true
var current_voice_name: String = ""
var voice_infinite_repeat: bool = false
var bgm_enabled: bool = true
var se_enabled: bool = true
var loop_se_enabled: bool = true
var voice_enabled: bool = true

var _bgm_fade_tween: Tween = null
var _paused_by_os: bool = false
var _was_bgm_playing: bool = false
var _was_loop_se_playing: bool = false

func setup(p_engine: Object) -> void:
	engine = p_engine
	bgm_player = _make_player("BGM")
	se_loop_player = _make_player("SE_Loop")
	se_oneshot_1 = _make_player("SE_OneShot")
	se_oneshot_2 = _make_player("SE_OneShot")
	ui_se_player = _make_player("SE_OneShot")
	voice_player = _make_player("Voice")
	se_oneshot_1.finished.connect(func(): se_oneshot_1.stream = null)
	se_oneshot_2.finished.connect(func(): se_oneshot_2.stream = null)
	ui_se_player.finished.connect(func(): ui_se_player.stream = null)
	voice_player.finished.connect(_on_voice_finished)

func _make_player(bus_name: String) -> AudioStreamPlayer:
	var p := AudioStreamPlayer.new()
	p.bus = bus_name
	add_child(p)
	return p

func _on_voice_finished() -> void:
	if voice_infinite_repeat and not current_voice_name.is_empty() and voice_enabled:
		if voice_player.stream != null:
			voice_player.play()

func apply_config(cfg: Dictionary) -> void:
	bgm_enabled = bool(cfg.get("bgm_on", true))
	se_enabled = bool(cfg.get("se_on", true))
	loop_se_enabled = bool(cfg.get("loop_se_on", true))
	voice_enabled = bool(cfg.get("voice_master_on", true))
	voice_infinite_repeat = bool(cfg.get("voice_infinite_repeat", false))

	_set_bus("Master", float(cfg.get("master_volume", 1.0)), false)
	_set_bus("BGM", float(cfg.get("bgm_volume", 0.8)), bool(cfg.get("bgm_mute", false)) or not bgm_enabled)
	_set_bus("SE_Loop", float(cfg.get("se_volume", 0.85)), bool(cfg.get("se_mute", false)) or not se_enabled or not loop_se_enabled)
	_set_bus("SE_OneShot", float(cfg.get("se_volume", 0.85)), bool(cfg.get("se_mute", false)) or not se_enabled)
	_set_bus("Voice", float(cfg.get("voice_volume", 1.0)), bool(cfg.get("voice_mute", false)) or not voice_enabled)
	_set_bus("Movie", float(cfg.get("bgm_volume", 0.8)), bool(cfg.get("bgm_mute", false)))

func _set_bus(bus_name: String, linear_vol: float, muted: bool) -> void:
	var idx := AudioServer.get_bus_index(bus_name)
	if idx < 0:
		push_warning("[Audio] 未找到音频总线: %s" % bus_name)
		return
	var eff_mute := muted or linear_vol <= 0.001
	AudioServer.set_bus_mute(idx, eff_mute)
	var db := linear_to_db(clampf(linear_vol, 0.0001, 1.0))
	AudioServer.set_bus_volume_db(idx, db)

func _kill_bgm_tween() -> void:
	if _bgm_fade_tween != null and is_instance_valid(_bgm_fade_tween):
		_bgm_fade_tween.kill()
	_bgm_fade_tween = null

func play_bgm(name: String, looping: bool, fade_in_sec: float = 0.0) -> void:
	if name.is_empty():
		stop_bgm()
		return
	if name == current_bgm_name and bgm_player.playing:
		if current_bgm_loop != looping and bgm_player.stream is AudioStreamOggVorbis:
			(bgm_player.stream as AudioStreamOggVorbis).loop = looping
			current_bgm_loop = looping
		return
	var buf: PackedByteArray = engine.get_bgm_ogg(name)
	if buf.is_empty():
		push_warning("[Audio] BGM 资产缺失: %s" % name)
		return
	var stream := AudioStreamOggVorbis.load_from_buffer(buf)
	if stream == null:
		push_warning("[Audio] BGM Ogg 解码失败: %s" % name)
		return
	_kill_bgm_tween()
	stream.loop = looping
	current_bgm_name = name
	current_bgm_loop = looping
	bgm_player.stream = stream
	if fade_in_sec > 0.02:
		bgm_player.volume_db = -36.0
		bgm_player.play()
		_bgm_fade_tween = create_tween()
		_bgm_fade_tween.tween_property(bgm_player, "volume_db", 0.0, fade_in_sec)
	else:
		bgm_player.volume_db = 0.0
		bgm_player.play()

func stop_bgm() -> void:
	_kill_bgm_tween()
	current_bgm_name = ""
	bgm_player.stop()
	bgm_player.volume_db = 0.0
	bgm_player.stream = null

func play_se(ch: int, name: String, looping: bool) -> void:
	if name.is_empty():
		return
	var buf: PackedByteArray = engine.get_se_ogg(name)
	if buf.is_empty():
		push_warning("[Audio] SE 资产缺失: %s" % name)
		return
	var stream := AudioStreamOggVorbis.load_from_buffer(buf)
	if stream == null:
		push_warning("[Audio] SE Ogg 解码失败: %s" % name)
		return
	stream.loop = looping
	if ch == 0:
		se_loop_player.stream = stream
		se_loop_player.play()
	elif ch == 1:
		se_oneshot_1.stream = stream
		se_oneshot_1.play()
	else:
		se_oneshot_2.stream = stream
		se_oneshot_2.play()

## 播放独立 UI 确认音效（原版 決定音００１.wav，不抢占剧情 ch=1/2 声道）
func play_ui_ok() -> void:
	if engine == null or ui_se_player == null or not se_enabled:
		return
	var buf: PackedByteArray = engine.get_se_ogg("決定音００１")
	if buf.is_empty():
		return
	var stream := AudioStreamOggVorbis.load_from_buffer(buf)
	if stream == null:
		return
	stream.loop = false
	ui_se_player.stream = stream
	ui_se_player.play()

func stop_se(ch: int) -> void:
	if ch == 0:
		se_loop_player.stop()
		se_loop_player.stream = null
	elif ch == 1:
		se_oneshot_1.stop()
		se_oneshot_1.stream = null
	elif ch == 2:
		se_oneshot_2.stop()
		se_oneshot_2.stream = null

func stop_all_se() -> void:
	stop_se(0)
	stop_se(1)
	stop_se(2)
	if ui_se_player != null:
		ui_se_player.stop()
		ui_se_player.stream = null

func play_voice(name: String) -> void:
	if name.is_empty():
		stop_voice()
		return
	var buf: PackedByteArray = engine.get_voice_ogg(name)
	if buf.is_empty():
		push_warning("[Audio] Voice 资产缺失: %s" % name)
		return
	var stream := AudioStreamOggVorbis.load_from_buffer(buf)
	if stream == null:
		push_warning("[Audio] Voice Ogg 解码失败: %s" % name)
		return
	stream.loop = false
	current_voice_name = name
	voice_player.stream = stream
	voice_player.play()

func stop_voice() -> void:
	current_voice_name = ""
	voice_player.stop()
	voice_player.stream = null

func is_voice_playing() -> bool:
	return voice_player != null and voice_player.playing

## iOS 退后台 / 来电中断保护
func on_app_paused() -> void:
	if _paused_by_os:
		return
	_paused_by_os = true
	_was_bgm_playing = bgm_player.playing
	_was_loop_se_playing = se_loop_player.playing
	bgm_player.stream_paused = true
	se_loop_player.stream_paused = true
	se_oneshot_1.stream_paused = true
	se_oneshot_2.stream_paused = true
	voice_player.stream_paused = true

func on_app_resumed() -> void:
	if not _paused_by_os:
		return
	_paused_by_os = false
	bgm_player.stream_paused = not _was_bgm_playing
	se_loop_player.stream_paused = not _was_loop_se_playing
	se_oneshot_1.stream_paused = false
	se_oneshot_2.stream_paused = false
	voice_player.stream_paused = false
