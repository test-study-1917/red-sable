// @vitest-environment happy-dom

import { render, screen } from '@testing-library/svelte';
import userEvent from '@testing-library/user-event';
import { expect, test, vi } from 'vitest';

import { supporterAppearance } from './variants.js';
import SupporterBadgePicker from './SupporterBadgePicker.svelte';

test('typing a hex colour commits it', async () => {
  const onChange = vi.fn();
  render(SupporterBadgePicker, {
    value: supporterAppearance({ variant: 'custom' }),
    onChange,
  });

  const input = screen.getByRole('textbox', { name: /hex/i });
  await userEvent.clear(input);
  await userEvent.type(input, '#112233');
  await userEvent.tab();

  expect(onChange).toHaveBeenCalledWith({ color: '#112233' });
});

test.each([
  ['Custom', 'custom'],
  ['Ukraine', 'ukraine'],
  ['Palestine', 'palestine'],
])('selects the %s sable badge', async (label, variant) => {
  const onChange = vi.fn();
  render(SupporterBadgePicker, { value: supporterAppearance(), onChange });

  expect(document.querySelectorAll('.badge-picker > .badge-options input')).toHaveLength(4);
  expect(screen.getByRole('radio', { name: 'Gold' })).toBeChecked();
  await userEvent.click(screen.getByRole('radio', { name: label }));

  expect(onChange).toHaveBeenCalledWith({ variant });
});
