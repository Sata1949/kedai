// ThinkingBubble 组件单测(Phase 2 · P2-2):
// - 流式纯思考阶段默认展开且显示「思考中…」;
// - 正文开始流出或生成结束后自动折叠为「思考过程」;
// - 用户手动点击切换后尊重手动偏好。
// @vitest-environment jsdom
import { describe, it, expect } from 'vitest';
import { mount } from '@vue/test-utils';
import ThinkingBubble from './ThinkingBubble.vue';

describe('ThinkingBubble', () => {
  it('流式纯思考阶段默认展开,正文到来或结束后自动折叠', async () => {
    const wrapper = mount(ThinkingBubble, {
      props: { text: '先分析角色当前情绪', streaming: true, hasContent: false },
    });
    expect(wrapper.text()).toContain('思考中…');
    expect(wrapper.find('.sv-thinking-body').exists()).toBe(true);
    expect(wrapper.find('.sv-thinking-pre').text()).toBe('先分析角色当前情绪');

    // 正文开始到达 → 自动收起不遮挡正文
    await wrapper.setProps({ hasContent: true });
    expect(wrapper.text()).toContain('思考过程');
    expect(wrapper.find('.sv-thinking-body').exists()).toBe(false);

    // 结束后保持折叠
    await wrapper.setProps({ streaming: false });
    expect(wrapper.find('.sv-thinking-body').exists()).toBe(false);
  });

  it('历史消息默认折叠,点击按钮可展开与收起', async () => {
    const wrapper = mount(ThinkingBubble, {
      props: { text: '历史思考链内容', streaming: false, hasContent: true },
    });
    const btn = wrapper.find('.sv-thinking-toggle');
    expect(btn.attributes('aria-expanded')).toBe('false');
    expect(wrapper.find('.sv-thinking-body').exists()).toBe(false);

    await btn.trigger('click');
    expect(btn.attributes('aria-expanded')).toBe('true');
    expect(wrapper.find('.sv-thinking-pre').text()).toBe('历史思考链内容');

    await btn.trigger('click');
    expect(btn.attributes('aria-expanded')).toBe('false');
    expect(wrapper.find('.sv-thinking-body').exists()).toBe(false);
  });
});
