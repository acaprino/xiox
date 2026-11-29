// Settings, the fourth view: Appearance and About Xiox (the version, the Winapp2 rules and where they come from, the attribution Winapp2
// asks for). A setting is not a decision about the window, so it is not a dialog. The theme is the palette's (light, dark and the
// system's, the same three commands in every app), so there is no switch for it here; glass is the person's choice, in a window of its
// own only, and it applies at once.
import { useGlass, useWindow } from '@acaprino/imago';
import { useCommandPalette } from '@acaprino/sigrid/assemblies';
import { SettingRow } from '@acaprino/sigrid/components';
import { Panel } from '@acaprino/sigrid/layout';
import { Button, Column, Icon, Section, Switch, Text, TextList } from '@acaprino/sigrid/primitives';
import { DescriptionList } from '@acaprino/sigrid/components';
import { formatWhen } from '../format.ts';
import type { AboutView, SentinelSettings, SentinelView } from '../types.ts';

/** The icon by the clock: whether closing the window leaves it, whether it appears at sign-in and watches for growth. */
function Sentinel({ sentinel, onChange }: { sentinel: SentinelView; onChange: (settings: SentinelSettings) => void }) {
  const { inTray, startWithWindows, watch, alerts } = sentinel;
  // Every change starts from the current switches: a switch left out would go back to its default.
  const change = (changed: Partial<SentinelSettings>) => onChange({ inTray, startWithWindows, watch, ...changed });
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
      {alerts.length === 0 ? null : (
        <Column gap="sm">
          <Text variant="strong">Recent alerts</Text>
          <TextList items={alerts.map((alert, at) => <Text key={`${alert.atMs}:${at}`} pre>{`${formatWhen(alert.atMs)} · ${alert.text}`}</Text>)} />
        </Column>
      )}
    </Section>
  );
}

export function Settings({ about, sentinel, onSentinel }: { about: AboutView; sentinel: SentinelView | null; onSentinel: (settings: SentinelSettings) => void }) {
  const [glass, setGlass] = useGlass();
  const own = useWindow().own;
  const palette = useCommandPalette();
  return (
    <Panel title="Settings" subtitle={sentinel?.available ? 'Appearance, Sentinel and About' : 'Appearance and About'}>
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
        </Section>
        {sentinel?.available ? <Sentinel sentinel={sentinel} onChange={onSentinel} /> : null}
        <Section id="settings-about" title="About Xiox" icon={<Icon name="info" />}>
          <DescriptionList aria-label="About Xiox" items={[{ name: 'Version', value: about.version }, { name: 'Rules', value: about.winapp2 }]} />
          <Text as="p" variant="muted">{about.attribution}</Text>
        </Section>
      </Column>
    </Panel>
  );
}
