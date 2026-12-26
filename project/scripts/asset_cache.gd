extends RefCounted
## Godot 侧纹理上传与复用工具（遵循 GPU 纹理复用 update() 与遮罩禁 Mipmap 红线）

var engine: Object
var _parts_cache: Dictionary = {} # name -> { "tex": ImageTexture, "meta": Dictionary }

func _init(p_engine: Object) -> void:
	engine = p_engine

## 从 Rust 图像字典创建 Image（支持 RGBA8 与 L8 遮罩）
static func dict_to_image(d: Dictionary) -> Image:
	if not d.get("ok", false):
		return null
	var w: int = int(d.get("w", 0))
	var h: int = int(d.get("h", 0))
	var data: PackedByteArray = d.get("data", PackedByteArray())
	if w <= 0 or h <= 0 or data.is_empty():
		return null
	var fmt_str: String = str(d.get("format", "RGBA8"))
	var fmt := Image.FORMAT_L8 if fmt_str == "L8" else Image.FORMAT_RGBA8
	return Image.create_from_data(w, h, false, fmt, data)

## 复用已有 ImageTexture 调用 update()（尺寸相同时零显存重新分配；不同时重建）
static func upload_reuse(existing: ImageTexture, d: Dictionary) -> ImageTexture:
	var img := dict_to_image(d)
	if img == null:
		return null
	if existing != null and existing.get_width() == img.get_width() and existing.get_height() == img.get_height():
		var cur_img := existing.get_image()
		if cur_img != null and cur_img.get_format() == img.get_format():
			existing.update(img)
			return existing
	return ImageTexture.create_from_image(img)

## 加载 PARTS 部件纹理与 APS 元数据（常驻小量 UI 图集）
func get_parts(parts_name: String) -> Dictionary:
	if _parts_cache.has(parts_name):
		return _parts_cache[parts_name]
	var d: Dictionary = engine.get_parts_image(parts_name)
	var img := dict_to_image(d)
	if img == null:
		return {}
	var tex := ImageTexture.create_from_image(img)
	var meta: Dictionary = {}
	var meta_s: String = str(d.get("meta_json", ""))
	if not meta_s.is_empty():
		var parsed = JSON.parse_string(meta_s)
		if typeof(parsed) == TYPE_DICTIONARY:
			meta = parsed
	var entry := { "tex": tex, "meta": meta, "w": img.get_width(), "h": img.get_height() }
	_parts_cache[parts_name] = entry
	return entry

## 从 PARTS 垂直条状多帧图集切片（如 2 帧按钮或 5 帧调律按钮）
func get_parts_frame(parts_name: String, frame_idx: int, total_frames: int) -> Texture2D:
	var info := get_parts(parts_name)
	if info.is_empty():
		return null
	var tex: Texture2D = info["tex"]
	var w: int = info["w"]
	var h: int = info["h"]
	if total_frames <= 1:
		return tex
	var fh: int = h / total_frames
	var clamped: int = clampi(frame_idx, 0, total_frames - 1)
	var atlas := AtlasTexture.new()
	atlas.atlas = tex
	atlas.region = Rect2(0, clamped * fh, w, fh)
	return atlas

## 按 APS 元数据中指定 pattern 索引切取首帧矩形
func get_parts_pattern_frame(parts_name: String, pat_idx: int, cell_idx: int = 0) -> Texture2D:
	var info := get_parts(parts_name)
	if info.is_empty():
		return null
	var tex: Texture2D = info["tex"]
	var meta: Dictionary = info.get("meta", {})
	var aps = meta.get("aps", null)
	if typeof(aps) == TYPE_DICTIONARY:
		var pats: Array = aps.get("patterns", [])
		if pat_idx >= 0 and pat_idx < pats.size():
			var cells: Array = pats[pat_idx].get("cells", [])
			if cell_idx >= 0 and cell_idx < cells.size():
				var c: Array = cells[cell_idx]
				if c.size() >= 4:
					var l: int = int(c[0])
					var t: int = int(c[1])
					var r: int = int(c[2])
					var b: int = int(c[3])
					if r > l and b > t:
						var atlas := AtlasTexture.new()
						atlas.atlas = tex
						atlas.region = Rect2(l, t, r - l, b - t)
						return atlas
	return tex

func clear_parts_cache() -> void:
	_parts_cache.clear()
