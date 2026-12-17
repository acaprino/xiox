// Settings, the fourth view: Appearance and About Xiox (the version, the Winapp2 rules and where they come from, the attribution Winapp2
// asks for). A setting is not a decision about the window, so it is not a dialog. The theme is the palette's (light, dark and the
// system's, the same three commands in every app), so there is no switch for it here; glass is the person's choice, in a window of its
// own only, and it applies at once.
import { useGlass, useMotionChoice, useSoundChoice, useWindow } from '@acaprino/sigrid/shell';
import { MotionChoice, SoundSettings, useCommandPalette } from '@acaprino/sigrid/assemblies';
import { SettingRow } from '@acaprino/sigrid/components';
import { Panel } from '@acaprino/sigrid/layout';
import { Button, Column, Icon, RadioGroup, RadioGroupItem, Section, Separator, Switch, Text, TextList } from '@acaprino/sigrid/primitives';
import { DescriptionList } from '@acaprino/sigrid/components';
import { formatAlertWhen } from '../format.ts';
import type { AboutView, AutoClean, ConfirmationsView, SentinelSettings, SentinelView } from '../types.ts';

const EVERY = [{ days: 1, label: 'Every day' }, { days: 7, label: 'Every week' }, { days: 30, label: 'Every month' }];

function Automatic({ sentinel, onChange }: { sentinel: SentinelView; onChange: (chosen: AutoClean) => void }) {
  const { auto, inTray } = sentinel;
  const change = (changed: Partial<AutoClean>) => onChange({ ...auto, ...changed });
  return (
    <Column gap="sm">
      <SettingRow
        label="Clean automatically"
        description="Uses your selection in Cleanup. Check Automatic cleaning in an item's Details to see whether it is eligible. Permanently deletes eligible files in your profile that were last changed and created at least 24 hours ago, while Xiox is closed."
        control={<Switch aria-label="Clean automatically" checked={inTray && auto.enabled} disabled={!inTray} onCheckedChange={(on) => change({ enabled: on })} />}
      />
      {inTray && auto.enabled ? (
        <RadioGroup aria-label="How often" value={String(auto.everyDays)} onValueChange={(days) => change({ everyDays: Number(days) })}>
          {EVERY.map((e) => <RadioGroupItem key={e.days} value={String(e.days)}>{e.label}</RadioGroupItem>)}
        </RadioGroup>
      ) : null}
    </Column>
  );
}

/** The icon by the clock: whether closing the window leaves it, whether it appears at sign-in, watches for growth and records installations. */
function Sentinel({ sentinel, onChange, onAutoClean }: { sentinel: SentinelView; onChange: (settings: SentinelSettings) => void; onAutoClean: (chosen: AutoClean) => void }) {
  const { inTray, startWithWindows, watch, recordInstalls, alerts } = sentinel;
  const now = Date.now();
  // Every change starts from the current switches: a switch left out would go back to its default.
  const change = (changed: Partial<SentinelSettings>) => onChange({ inTray, startWithWindows, watch, recordInstalls, ...changed });
  return (
    <Section id="settings-sentinel" title="Sentinel" icon={<Icon name="pin" />}>
      <SettingRow
        label="Keep Xiox in the tray"
        description="Closing the window leaves an icon by the clock; open Xiox again from there."
        control={<Switch aria-label="Keep Xiox in the tray" checked={inTray} onCheckedChange={(on) => change({ inTray: on })} />}
      />
      <SettingRow
        label="Start with Windows"
        description="The icon appears when you sign in. No administrator prompt until you open the window."
        control={<Switch aria-label="Start with Windows" checked={inTray && startWithWindows} disabled={!inTray} onCheckedChange={(on) => change({ startWithWindows: on })} />}
      />
      <SettingRow
        label="Watch for growth"
        description="Notifies you when a disk fills up or a project you use grows."
        control={<Switch aria-label="Watch for growth" checked={inTray && watch} disabled={!inTray} onCheckedChange={(on) => change({ watch: on })} />}
      />
      <SettingRow
        label="Record installations"
        description="Notes what each installation creates, so that Programs can remove all of it later, even what its uninstaller leaves."
        control={<Switch aria-label="Record installations" checked={inTray && recordInstalls} disabled={!inTray} onCheckedChange={(on) => change({ recordInstalls: on })} />}
      />
      <Automatic sentinel={sentinel} onChange={onAutoClean} />
      {alerts.length === 0 ? null : (
        <Column gap="sm">
          <Text variant="strong">Recent alerts</Text>
          <TextList items={alerts.map((alert, at) => <Text key={`${alert.atMs}:${at}`} pre>{`${formatAlertWhen(alert.atMs, now)} · ${alert.text}`}</Text>)} />
        </Column>
      )}
    </Section>
  );
}

function Confirmations({ confirmations, onReset }: { confirmations: ConfirmationsView; onReset: () => void }) {
  const count = confirmations.remembered;
  const description =
    count === 0
      ? 'Confirmation is shown before every cleanup in Cleanup and Developers.'
      : `Confirmation is skipped for ${count.toLocaleString('en-US')} remembered ${count === 1 ? 'item' : 'items'}. Any newly selected item still asks for confirmation.`;
  return (
    <Section id="settings-confirmations" title="Confirmations" icon={<Icon name="check" />}>
      <SettingRow
        label="Skip confirmation"
        description={description}
        control={
          <Button variant="outline" size="sm" disabled={count === 0} onClick={onReset}>
            Restore confirmations
          </Button>
        }
      />
    </Section>
  );
}

export function Settings({
  about,
  sentinel,
  confirmations,
  onSentinel,
  onAutoClean,
  onResetConfirmations,
}: {
  about: AboutView;
  sentinel: SentinelView | null;
  confirmations: ConfirmationsView | null;
  onSentinel: (settings: SentinelSettings) => void;
  onAutoClean: (chosen: AutoClean) => void;
  onResetConfirmations: () => void;
}) {
  const [glass, setGlass] = useGlass();
  const [motion, changeMotion] = useMotionChoice();
  const [sound, changeSound] = useSoundChoice();
  const own = useWindow().own;
  const palette = useCommandPalette();
  return (
    <Panel title="Settings" subtitle={sentinel?.available ? 'Appearance, Confirmations, Sentinel and About' : 'Appearance, Confirmations and About'}>
      <Column gap="xl" pad="lg" width="prose">
        <Section id="settings-appearance" title="Appearance" icon={<Icon name="appearance" />}>
          <SettingRow
            label="Theme"
            description="Light or dark with the switch of the title bar; the system's look, with light and dark, is in the palette of every app."
            control={<Button variant="outline" size="sm" onClick={() => palette.setOpen(true)}>Open the commands</Button>}
          />
          {/* A browser has no glass: the setting is in a window of its own. */}
          {own ? (
            <SettingRow
              label="Glass window"
              description="Windows' acrylic behind the page: a blurred, tinted copy of the desktop. It changes at once; the same choice is the command Glass of the palette."
              control={<Switch aria-label="Glass window" checked={glass} onCheckedChange={setGlass} />}
            />
          ) : null}
          <Separator />
          <MotionChoice value={motion} onChange={changeMotion} />
          <Separator />
          <SoundSettings value={sound} onChange={changeSound} />
        </Section>
        {confirmations !== null ? <Confirmations confirmations={confirmations} onReset={onResetConfirmations} /> : null}
        {sentinel?.available ? <Sentinel sentinel={sentinel} onChange={onSentinel} onAutoClean={onAutoClean} /> : null}
        <Section id="settings-about" title="About Xiox" icon={<Icon name="info" />}>
          <DescriptionList aria-label="About Xiox" items={[{ name: 'Version', value: about.version }, { name: 'Rules', value: about.winapp2 }]} />
          <Text as="p" variant="muted">{about.attribution}</Text>
        </Section>
      </Column>
    </Panel>
  );
}
