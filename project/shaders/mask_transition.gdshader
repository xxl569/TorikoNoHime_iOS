shader_type canvas_item;
// GLES3 / Metal 双兼容转场遮罩着色器
// 反汇编实证公式 (CAlphaMaskFadeAPI 0x451A70):
//   新画面显露 alpha = clamp(progress * 2.0 - mask, 0.0, 1.0)
// 本节点绘制「旧画面快照 ViewportTexture」，因此旧画面剩余不透明度为 1.0 - reveal_alpha。

uniform float progress : hint_range(0.0, 1.0) = 0.0;
uniform bool use_mask = false;
uniform sampler2D mask_tex : filter_linear, repeat_disable;

void fragment() {
    vec4 old_col = texture(TEXTURE, UV);
    float reveal = progress;
    if (use_mask) {
        float m = texture(mask_tex, UV).r;
        reveal = clamp(progress * 2.0 - m, 0.0, 1.0);
    }
    COLOR = vec4(old_col.rgb, old_col.a * (1.0 - reveal));
}
