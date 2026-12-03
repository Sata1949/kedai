// @vitest-environment jsdom
import { afterEach, describe, expect, it } from 'vitest';
import { flushPromises, mount } from '@vue/test-utils';
import FeedbackHost from './FeedbackHost.vue';
import { askConfirm, askPrompt, resetFeedbackState, showToast } from '../composables/useFeedback';

afterEach(() => {
  resetFeedbackState();
});

describe('FeedbackHost 非阻塞提示与确认/输入弹窗宿主', () => {
  it('展示 Toast 并支持点击关闭', async () => {
    const wrapper = mount(FeedbackHost, { attachTo: document.body });
    showToast('已创建分支', 'success', 0);
    await flushPromises();
    expect(wrapper.find('.kd-toast-item').text()).toContain('已创建分支');
    await wrapper.find('.kd-toast-item').trigger('click');
    await flushPromises();
    expect(wrapper.find('.kd-toast-item').exists()).toBe(false);
    wrapper.unmount();
  });

  it('挂载宿主后 askConfirm 与 askPrompt 走自定义非阻塞弹窗完成确认与输入', async () => {
    const wrapper = mount(FeedbackHost, { attachTo: document.body });
    const confirmPromise = askConfirm({ title: '删除确认', message: '确定删除？', confirmText: '删除', danger: true });
    await flushPromises();
    expect(wrapper.find('.kd-dialog-title').text()).toBe('删除确认');
    await wrapper.find('.kd-dialog-actions .sv-btn.danger').trigger('click');
    expect(await confirmPromise).toBe(true);

    const promptPromise = askPrompt({ title: '重命名会话', defaultValue: '原名', confirmText: '保存' });
    await flushPromises();
    const input = wrapper.find<HTMLInputElement>('.kd-dialog-input');
    await input.setValue('新名字');
    await wrapper.find('.kd-dialog-actions .sv-btn.primary').trigger('click');
    expect(await promptPromise).toBe('新名字');
    wrapper.unmount();
  });
});
