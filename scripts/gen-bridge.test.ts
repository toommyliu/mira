import assert from "node:assert/strict";
import { test } from "node:test";

import { parseBridge, renderAs3, renderRust } from "./gen-bridge.ts";

const world = (body: string) => ({
  path: "as3/src/mira/game/World.as",
  text: `package mira.game
{
  [BridgeNamespace("world")]
  public class World
  {
${body}
  }
}`,
});

test("exports register under their namespace, sorted by name", () => {
  const source = world(`
    [BridgeExport]
    public static function reload():void {}

    [BridgeExport("isReady")]
    public static function isLoaded():Boolean { return true; }

    [BridgeIgnore]
    public static function helper():void {}
`);
  assert.equal(
    renderAs3(parseBridge([source])),
    `// AUTO-GENERATED FILE. DO NOT EDIT.
package mira.generated
{
  import mira.Externalizer;
  import mira.game.World;

  public class BridgeRegistryGenerated
  {
    public static function register(external:Externalizer):void
    {
      external.externalize("world.isReady", World.isLoaded);
      external.externalize("world.reload", World.reload);
    }
  }
}
`,
  );
});

test("a static method without bridge metadata is rejected with its location", () => {
  const source = world(`
    public static function forgotten(
      arg:String
    ):void {}
`);
  assert.throws(() => parseBridge([source]), /forgotten.*World\.as:7/);
});

test("two exports with the same name are rejected", () => {
  const source = world(`
    [BridgeExport("reload")]
    public static function a():void {}

    [BridgeExport("reload")]
    public static function b():void {}
`);
  assert.throws(() => parseBridge([source]), /Duplicate bridge export "world\.reload"/);
});

test("a default the generator can't reproduce is rejected", () => {
  const source = world(`
    [BridgeExport]
    public static function at(point:Object = new Object()):void {}
`);
  assert.throws(() => parseBridge([source]), /Unsupported default value/);
});

test("rust bindings pass declared defaults when an argument is omitted", () => {
  const source = world(`
    [BridgeExport]
    public static function jump(cell:String, pad:String = "Spawn"):void {}
`);
  assert.match(renderRust(parseBridge([source])), /pad\.unwrap_or\("Spawn"\)/);
});

test("an escaped backslash at the end of a default keeps the next parameter separate", () => {
  const source = world(String.raw`
    [BridgeExport]
    public static function jump(cell:String = "A,\\", pad:String = 'Spawn'):void {}
`);
  const rust = renderRust(parseBridge([source]));
  assert.ok(rust.includes(String.raw`cell.unwrap_or("A,\\")`));
  assert.ok(rust.includes('pad.unwrap_or("Spawn")'));
});

test("rust lists every export name for calls by name", () => {
  const source = world(`
    [BridgeExport]
    public static function jump(cell:String):void {}

    [BridgeExport("walk")]
    public static function walkTo(x:Number, y:Number):void {}
`);
  assert.match(
    renderRust(parseBridge([source])),
    /pub\(crate\) const EXPORTS: &\[&str\] = &\["world\.jump", "world\.walk"\];/,
  );
});

test("a parameter can take a Rust type that converts into a loader value", () => {
  const source = world(`
    [BridgeExport]
    [BridgeRustType("gameAction: GameAction")]
    public static
      function isActionAvailable(
        gameAction:String
      ):Boolean { return true; }
`);
  assert.match(
    renderRust(parseBridge([source])),
    /game_action: crate::bridge::GameAction[\s\S]*Value::from\(game_action\)/,
  );
  const unknown = world(`
    [BridgeExport]
    [BridgeRustType("action: GameAction")]
    public static function isActionAvailable(gameAction:String):Boolean { return true; }
`);
  assert.throws(() => parseBridge([unknown]), /unknown parameter action/);
});

test("wrapped signatures keep metadata, comments out of parameters, and punctuation in defaults", () => {
  const source = world(`
    [BridgeExport("go")]
    public static function jump(
      cell:String, // destination )
      pad: /* optional
        ) */ String = "Spawn), // here"
    )
      : String {}

    [BridgeIgnore]
    public static function helper(
      arg:String
    ):void {}

    [BridgeEvent("changed")]
    public function onChange(
      name:String
    ):void {}
`);
  const { exports, events } = parseBridge([source]);
  assert.equal(exports.length, 1);
  assert.equal(exports[0]?.name, "world.go");
  assert.equal(exports[0]?.location, source.path + ":8");
  assert.equal(exports[0]?.returnType, "String");
  assert.deepEqual(exports[0]?.parameters, [
    { kind: "required", name: "cell", type: "String" },
    {
      kind: "optional",
      name: "pad",
      type: "String",
      fallback: { kind: "string", value: "Spawn), // here" },
    },
  ]);
  assert.equal(events[0]?.name, "changed");
  assert.equal(events[0]?.location, source.path + ":21");
  assert.deepEqual(events[0]?.parameters, [{ kind: "required", name: "name", type: "String" }]);
});

test("backend methods use resolved defaults and exclude only extras", () => {
  const source = world(`
    [BridgeExport]
    public static function jump(cell:String, pad:String = "Spawn", target:Object = null):void {}
`);
  const sources = ["world", "tempInventory", "flash", "extras", "skua"].map((name) => ({
    ...source,
    text: source.text.replace('"world"', JSON.stringify(name)),
  }));
  const rust = renderRust(parseBridge(sources));
  assert.match(
    rust,
    /pub\(crate\) trait Backend:\s*FlashBackend \+ SkuaBackend \+ TempInventoryBackend \+ WorldBackend/,
  );
  assert.match(
    rust,
    /fn jump\(\s*&self,\s*cell: String,\s*pad: String,\s*target: Option<Value>,?\s*\) -> Result<\(\), BridgeError>;/,
  );
  assert.match(rust, /WorldBackend::jump\([\s\S]*?args\.or_else\(\|\| "Spawn"\.to_owned\(\)\)\?/);
  assert.doesNotMatch(rust, /trait ExtrasBackend/);
  assert.ok(rust.includes('"extras.jump" => return Err(BridgeError::Unsupported(callback))'));
  assert.match(rust, /"flash.jump" => \{\s*FlashBackend::jump/);
  assert.match(rust, /"skua.jump" => \{\s*SkuaBackend::jump/);
});
