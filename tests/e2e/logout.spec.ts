import { expect, localLogin, test, SIGNED_OUT } from './fixtures/test';

test.use({ storageState: SIGNED_OUT });

const ROOM_ID = '!room:example.test';

test('signing out reaches the sign-in page without a render failure', async ({
  page,
  app,
  freshLogin,
}) => {
  await localLogin(page.context());
  const account = await freshLogin();
  const unhandled: string[] = [];
  page.on('console', (message) => {
    if (message.type() === 'error' && message.text().includes('unhandled error')) {
      unhandled.push(message.text());
    }
  });
  const roomId = await account.createRoom({ name: 'Logout room' });
  await account.sendMessage(roomId, 'Before logging out');
  await app.openRoom(roomId);

  const deviceCount = async () => {
    const response = await account.request<{ devices: unknown[] }>('GET', 'client/v3/devices');
    return response.devices.length;
  };
  const signedIn = await deviceCount();

  await page.goto('/settings/account');
  await page.getByRole('button', { name: 'Log out' }).click();
  await page
    .getByRole('dialog', { name: 'Log out', exact: true })
    .getByRole('button', { name: 'Log out' })
    .click();

  await expect(page).toHaveURL(/\/login$/, { timeout: 20_000 });
  await expect(page.getByRole('combobox', { name: 'Account provider' })).toBeVisible();
  await expect.poll(deviceCount).toBe(signedIn - 1);
  expect(unhandled).toEqual([]);
});

test('dismissing the unverified-session warning leaves Settings open', async ({
  page,
  app,
  installRoomCore,
}) => {
  await installRoomCore('unverified');
  await app.openRoom(ROOM_ID);
  await app.quickTools.getByRole('link', { name: 'Settings' }).click();
  await expect(page.getByRole('dialog', { name: 'Settings' })).toBeVisible();

  await page.getByRole('button', { name: 'Log out' }).click();
  const warning = page.getByRole('dialog', { name: 'You could lose your encrypted messages' });
  await expect(warning).toBeVisible();

  await warning.getByRole('button', { name: 'Cancel' }).click();

  await expect(warning).toBeHidden();
  await expect(page).toHaveURL(/\/settings\/account$/);
  await expect(page.getByRole('dialog', { name: 'Settings' })).toBeVisible();
});
