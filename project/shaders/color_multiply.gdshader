shader_type canvas_item;
// GLES3 / Metal 双兼容乘法色调滤镜（Op58: #B4B4B4 灰暗 / #FF0000 血红 / #FFFFFF 原色）

uniform vec3 tint_color = vec3(1.0, 1.0, 1.0);

void fragment() {
    vec4 col = texture(TEXTURE, UV);
    COLOR = vec4(col.rgb * tint_color, col.a);
}
