import { Card, EmptyState } from "../components/ui";

export default function GamePad() {
  return (
    <div className="mx-auto max-w-5xl space-y-4">
      <h1 className="text-lg font-semibold">Game UX</h1>
      <p className="text-xs text-gray-500">
        Key mapping routes input through ADB and may have 100–300 ms latency.
        Suitable for casual games, not competitive real-time gaming.
      </p>
      <Card>
        <EmptyState
          icon="🎮"
          title="No key mapping profiles"
          hint="Create a profile to map keyboard keys to screen taps and swipes."
        />
      </Card>
    </div>
  );
}
