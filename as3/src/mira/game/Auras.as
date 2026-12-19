package mira.game {
  import flash.external.ExternalInterface;
  import flash.utils.getTimer;

  [BridgeNamespace("player")]
  public class Auras {
    private static const STALE_MS:int = 10000;
    private static const NON_ASCII:RegExp = /[^\x00-\x7f]/;

    private static function lowercase(name:String):String {
      return NON_ASCII.test(name) ? ExternalInterface.call("lowercaseAuraName", name) : name.toLowerCase();
    }

    private static function appliedByName(leaf:Object):Object {
      var byName:Object = {};
      for each (var aura:Object in leaf.auras) {
        if (aura != null && !byName.hasOwnProperty(aura.nam)) {
          byName[aura.nam] = aura;
        }
      }

      return byName;
    }

    private static function active(hud:Object, clock:int):Boolean {
      return hud != null && !(hud.end > 0 && clock > hud.end + STALE_MS);
    }

    private static function row(name:String, hud:Object, aura:Object, now:Number, clock:int):Object {
      return {
        seq: hud.seq,
        name: name,
        value: aura ? aura.val : null,
        stack: hud.n,
        category: aura ? aura.cat : null,
        icon: hud.icon,
        persistent: hud.persist == true,
        duration: hud.dur,
        expiresAt: hud.end > 0 ? now + (hud.end - clock) : null
      };
    }

    private static function matchName(leaf:Object, wanted:String, clock:int, earliest:Boolean):String {
      if (!leaf || !wanted) {
        return null;
      }

      var best:String = null;
      for (var name:String in leaf.hudAuras) {
        var hud:Object = leaf.hudAuras[name];
        if (!active(hud, clock) || lowercase(name) != wanted) {
          continue;
        }
        if (!earliest) {
          return name;
        }
        if (best == null || Number(hud.seq) < Number(leaf.hudAuras[best].seq)) {
          best = name;
        }
      }
      return best;
    }

    [BridgeExport]
    public static function hasAura(lowercaseName:String):Boolean {
      var me:Object = Player.avatar();
      return me != null && matchName(me.dataLeaf, lowercaseName, getTimer(), false) != null;
    }

    [BridgeExport]
    public static function getAura(lowercaseName:String):Object {
      var me:Object = Player.avatar();
      var leaf:Object = me ? me.dataLeaf : null;
      var clock:int = getTimer();
      var key:String = matchName(leaf, lowercaseName, clock, true);
      if (key == null) {
        return null;
      }

      var applied:Object = null;
      for each (var aura:Object in leaf.auras) {
        if (aura && String(aura.nam) == key) {
          applied = aura;
          break;
        }
      }
      return row(key, leaf.hudAuras[key], applied, new Date().getTime(), clock);
    }

    [BridgeIgnore]
    public static function rows(leaf:Object):Array {
      var rows:Array = [];
      if (leaf == null) {
        return rows;
      }

      var applied:Object = appliedByName(leaf);
      var now:Number = new Date().getTime();
      var clock:int = getTimer();
      for (var name:String in leaf.hudAuras) {
        var hud:Object = leaf.hudAuras[name];
        if (!active(hud, clock)) {
          continue;
        }

        var aura:Object = applied.hasOwnProperty(name) ? applied[name] : null;
        rows.push(row(name, hud, aura, now, clock));
      }
      rows.sortOn("seq", Array.NUMERIC);

      return rows;
    }
  }
}
