// @vitest-environment jsdom
import { describe, expect, it } from 'vitest';
import { mount } from '@vue/test-utils';
import TitleText from './TitleText.vue';

describe('题名排版', () => {
  it('中文分隔符优先提供折行点，半角冒号留在时间里', () => {
    const text = '北岸日志：第 07 封回信｜TIDE-07 / 07:40';
    const wrapper = mount({ components: { TitleText }, template: '<h2><TitleText :text="text" /></h2>', setup: () => ({ text }) });
    expect(wrapper.element.textContent).toBe(text);
    expect(wrapper.findAll('.sv-title-phrase').map((part) => part.text())).toEqual([
      '北岸日志：', '第 07 封回信｜', 'TIDE-07 / 07:40',
    ]);
    expect(wrapper.findAll('wbr')).toHaveLength(2);
    expect(wrapper.findAll('.sv-title-unit').map((part) => part.text())).toEqual(['第 07 封', 'TIDE-07', '07:40']);
  });

  it('换会话时更新原文，包含尖括号的标题仍是纯文本', async () => {
    const wrapper = mount(TitleText, { props: { text: '上册——开篇' } });
    await wrapper.setProps({ text: '<em>下一章</em>' });
    expect(wrapper.text()).toBe('<em>下一章</em>');
    expect(wrapper.find('em').exists()).toBe(false);
  });
});
