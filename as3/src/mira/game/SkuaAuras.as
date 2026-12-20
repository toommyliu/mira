package mira.game {
  import flash.utils.getTimer;
  import mira.Main;

  [BridgeNamespace("skua")]
  public class SkuaAuras {
    private static const UNAVAILABLE:Number = 442;
    private static const NOT_APPLIED:Number = 444;
    private static const NO_MONSTER:String = "Error: Couldn't get Monster Object Tree";

    private static function player(name:String):* {
      var world:Object = Main.Game.world;
      return world && world.uoTree ? world.uoTree[name.toLowerCase()] : null;
    }

    private static function subjectLeaf(subject:String):Object {
      if (subject == "Self") {
        var sfc:Object = Main.Game.sfc;
        return sfc && sfc.myUserName ? player(sfc.myUserName) : null;
      }
      var world:Object = Main.Game.world;
      var target:Object = world && world.myAvatar ? world.myAvatar.target : null;
      return target ? target.dataLeaf : null;
    }

    // The HUD follows the selected avatar. The applied effects API reads the monster tree by map ID.
    private static function applied(subject:String):Object {
      var leaf:Object = subjectLeaf(subject);
      if (subject == "Self") {
        return leaf.auras;
      }
      return Main.Game.world.monTree[leaf ? leaf.MonMapID : 0].auras;
    }

    private static function active(aura:Object):Boolean {
      return aura && aura.nam && aura.e != 1;
    }

    private static function auraValue(aura:Object):* {
      return aura.val == null || isNaN(Number(aura.val)) ? 1 : aura.val;
    }

    private static function targetLeaf():Object {
      var target:Object = Skua.currentTarget();
      if (!target || !target.objData || (target.dataLeaf && target.dataLeaf.intState == 0)) {
        return null;
      }
      var world:Object = Main.Game.world;
      var id:Number = Number(target.objData.MonMapID);
      return id > 0 && id == int(id) && world.monTree ? world.monTree[id] : null;
    }

    private static function auraList(leaf:Object):String {
      return leaf ? JSON.stringify(rebuildAuraArray(leaf.auras)) : "[]";
    }

    [BridgeExport]
    public static function selfAuras():String {
      return auraList(subjectLeaf("Self"));
    }

    [BridgeExport]
    public static function targetAuras():String {
      return auraList(targetLeaf());
    }

    [BridgeExport]
    public static function hasActiveAura(subject:String, names:Array):Boolean {
      var leaf:Object = subject == "Self" ? subjectLeaf(subject) : targetLeaf();
      if (!leaf || !names) {
        return false;
      }
      for (var i:int = 0; i < names.length; i++) {
        if (names[i] != null) {
          names[i] = names[i].toLowerCase();
        }
      }
      for each (var aura:Object in leaf.auras as Array) {
        if (active(aura) && names.indexOf(aura.nam.toLowerCase()) >= 0) {
          return true;
        }
      }
      return false;
    }

    [BridgeExport]
    public static function getAuraStacks(subject:String, auraName:String):int {
      var leaf:Object = subjectLeaf(subject);
      if (!leaf || !leaf.hudAuras || auraName == null) {
        return 0;
      }
      var wanted:String = auraName.toLowerCase();
      var first:Object = null;
      for (var name:String in leaf.hudAuras) {
        var hud:Object = leaf.hudAuras[name];
        if (hud && name.toLowerCase() == wanted && (!first || int(hud.seq) < int(first.seq))) {
          first = hud;
        }
      }
      return first ? int(first.n) : 0;
    }

    [BridgeExport]
    public static function GetAuraSnapshots(subject:String):String {
      var leaf:Object = subjectLeaf(subject);
      if (!leaf || !leaf.hudAuras) {
        return "[]";
      }
      var rows:Array = [];
      var descriptions:Object = Main.Game.world.auraDescs;
      var now:int = getTimer();
      for (var name:String in leaf.hudAuras) {
        var hud:Object = leaf.hudAuras[name];
        if (!hud) {
          continue;
        }
        rows.push({
          nam: name,
          n: int(hud.n),
          dur: Number(hud.dur),
          seq: int(hud.seq),
          remaining: hud.end > now ? (hud.end - now) / 1000 : 0,
          persist: Boolean(hud.persist),
          icon: hud.icon || "",
          desc: (descriptions && descriptions[name]) || ""
        });
      }
      rows.sortOn("seq", Array.NUMERIC);
      return JSON.stringify(rows);
    }

    [BridgeExport]
    public static function GetAuraRuleStacks(subject:String, auraName:String):String {
      var leaf:Object = subjectLeaf(subject);
      if (!leaf || auraName == null) {
        return "0";
      }
      var wanted:String = auraName.toLowerCase();
      var value:Number = 0;
      for each (var aura:Object in leaf.auras) {
        if (active(aura) && aura.nam.toLowerCase() == wanted) {
          value += Number(auraValue(aura));
        }
      }
      var stacks:int = 0;
      for (var name:String in leaf.hudAuras) {
        var hud:Object = leaf.hudAuras[name];
        if (hud && name.toLowerCase() == wanted && hud.n > stacks) {
          stacks = hud.n;
        }
      }
      return String(Math.max(stacks, value));
    }

    [BridgeExport]
    public static function HasAnyActiveAura(subject:String, auraNames:String):String {
      try {
        var names:Array = auraNames.toLowerCase().replace(/^\s+|\s+$/g, "").split(/\s*,\s*/);
        for each (var aura:Object in applied(subject)) {
          if (active(aura) && names.indexOf(aura.nam.toLowerCase()) >= 0) {
            return "true";
          }
        }
      } catch (e:Error) {
        return "false";
      }
      return "false";
    }

    [BridgeExport]
    public static function GetPlayerAura(playerName:String):String {
      return auraList(player(playerName));
    }

    [BridgeExport]
    public static function GetMonsterAuraByName(monsterName:String):String {
      var world:Object = Main.Game.world;
      if (monsterName == null || !world || !world.monsters || !world.monTree) {
        return "[]";
      }
      var wanted:String = monsterName.toLowerCase();
      var monsters:Object = world.monsters;
      for (var i:int = monsters.length - 1; i >= 0; --i) {
        var monster:Object = monsters[i];
        if (Skua.hasMonsterData(monster) && monster.objData.strMonName.toLowerCase() == wanted) {
          return GetMonsterAuraByID(monster.objData.MonMapID);
        }
      }
      return NO_MONSTER;
    }

    [BridgeExport]
    public static function GetMonsterAuraByID(monID:int):String {
      var world:Object = Main.Game.world;
      if (!world || !world.monTree) {
        return "[]";
      }
      var leaf:Object = world.monTree[monID];
      return leaf ? JSON.stringify(rebuildAuraArray(leaf.auras)) : NO_MONSTER;
    }

    private static function rebuildAuraArray(auras:Object):Array {
      var result:Array = [];
      for each (var aura:Object in auras as Array) {
        if (!active(aura)) {
          continue;
        }
        var copy:Object = {};
        for (var key:String in aura) {
          copy[key] = key == "cLeaf" ? "cycle_" : aura[key];
        }
        copy.val = auraValue(aura);
        result.push(copy);
      }
      return result;
    }

    [BridgeExport]
    public static function GetAurasValue(subject:String, auraName:String):Number {
      try {
        var wanted:String = auraName.toLowerCase();
        for each (var aura:Object in applied(subject)) {
          if (active(aura) && aura.nam.toLowerCase() == wanted) {
            return Number(auraValue(aura));
          }
        }
      } catch (e:Error) {
        return UNAVAILABLE;
      }
      return NOT_APPLIED;
    }
  }
}
