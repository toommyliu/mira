package mira.game {
  import flash.utils.getTimer;
  import mira.Main;

  [BridgeNamespace("skua")]
  public class SkuaAuras {
    private static const UNAVAILABLE:Number = 442;
    private static const NOT_APPLIED:Number = 444;
    private static const NO_MONSTER:String = "Error: Couldn't get Monster Object Tree";

    private static function player(name:String):* {
      return Main.Game.world.uoTree[name.toLowerCase()];
    }

    private static function subjectLeaf(subject:String):Object {
      if (subject == "Self") {
        return player(Main.Game.sfc.myUserName);
      }
      var target:Object = Main.Game.world.myAvatar.target;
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

    [BridgeExport]
    public static function getSubjectAuras(subject:String):Array {
      return rebuildAuraArray(applied(subject));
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
      if (!leaf) {
        return "0";
      }
      var wanted:String = auraName.toLowerCase();
      var value:Number = 0;
      for each (var aura:Object in leaf.auras) {
        if (aura && aura.nam && aura.nam.toLowerCase() == wanted) {
          value += aura.val == null ? 1 : Number(aura.val);
        }
      }
      var stacks:int = 0;
      for (var name:String in leaf.hudAuras) {
        if (name.toLowerCase() == wanted) {
          stacks = int(leaf.hudAuras[name].n);
          break;
        }
      }
      return String(Math.max(stacks, value));
    }

    [BridgeExport]
    public static function HasAnyActiveAura(subject:String, auraNames:String):String {
      try {
        var names:Array = auraNames.toLowerCase().split(",");
        for (var i:int = 0; i < names.length; ++i) {
          names[i] = names[i].replace(/^\s+|\s+$/g, "");
        }
        for each (var aura:Object in applied(subject)) {
          if (aura && aura.nam && names.indexOf(aura.nam.toLowerCase()) >= 0) {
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
      var leaf:Object = player(playerName);
      return leaf ? JSON.stringify(rebuildAuraArray(leaf.auras)) : "[]";
    }

    [BridgeExport]
    public static function GetMonsterAuraByName(monsterName:String):String {
      var wanted:String = monsterName.toLowerCase();
      for each (var monster:Object in Main.Game.world.monsters) {
        var data:Object = monster.objData;
        if (data && data.strMonName.toLowerCase() == wanted) {
          return GetMonsterAuraByID(data.MonMapID);
        }
      }
      return NO_MONSTER;
    }

    [BridgeExport]
    public static function GetMonsterAuraByID(monID:int):String {
      var leaf:Object = Main.Game.world.monTree[monID];
      return leaf ? JSON.stringify(rebuildAuraArray(leaf.auras)) : NO_MONSTER;
    }

    [BridgeExport]
    public static function rebuildAuraArray(auras:Object):Array {
      var result:Array = [];
      for each (var aura:Object in auras as Array) {
        if (!aura || !aura.nam) {
          continue;
        }
        var copy:Object = {};
        for (var key:String in aura) {
          copy[key] = key == "cLeaf" ? "cycle_" : aura[key];
        }
        if (copy.val == null) {
          copy.val = 1;
        }
        result.push(copy);
      }
      return result;
    }

    [BridgeExport]
    public static function GetAurasValue(subject:String, auraName:String):Number {
      try {
        var wanted:String = auraName.toLowerCase();
        for each (var aura:Object in applied(subject)) {
          if (aura && aura.nam && aura.nam.toLowerCase() == wanted) {
            return aura.val == null ? 1 : Number(aura.val);
          }
        }
      } catch (e:Error) {
        return UNAVAILABLE;
      }
      return NOT_APPLIED;
    }

    [BridgeExport]
    public static function rebuilduoTree(playerName:String):Object {
      return copyLeaf(player(playerName));
    }

    [BridgeExport]
    public static function rebuildmonTree(monID:int):Object {
      return copyLeaf(Main.Game.world.monTree[monID]);
    }

    private static function copyLeaf(leaf:Object):Object {
      var copy:Object = {};
      for (var key:String in leaf) {
        copy[key] = key == "auras" ? rebuildAuraArray(leaf.auras) : leaf[key];
      }
      return copy;
    }
  }
}
