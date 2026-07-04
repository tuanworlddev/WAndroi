import SyncPanel from "../components/SyncPanel";

export default function Sync() {
  return (
    <div className="mx-auto max-w-3xl space-y-4">
      <div>
        <h1 className="text-lg font-semibold">Sync</h1>
        <p className="text-sm text-gray-500">
          Mirror one instance's input onto others — pick a master and its
          slaves. Useful for driving several accounts at once.
        </p>
      </div>
      <SyncPanel />
    </div>
  );
}
