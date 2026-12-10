package mira.game {
  import mira.Main;

  [BridgeNamespace("house")]
  public class House {
    [BridgeIgnore]
    public static function find(selector:Object):Object {
      return ItemLookup.find(Main.Game.world.myAvatar.houseitems, selector);
    }

    [BridgeExport]
    public static function getItems():Array {
      var rows:Array = [];
      for each (var item:Object in Main.Game.world.myAvatar.houseitems) {
        rows.push(Inventory.row(item));
      }

      return rows;
    }

    [BridgeExport]
    public static function getItem(selector:Object):Object {
      var item:Object = find(selector);
      return item ? Inventory.row(item) : null;
    }

    [BridgeExport]
    public static function getSlots():int {
      return Main.Game.world.myAvatar.objData.iHouseSlots;
    }

    [BridgeExport]
    public static function getUsedSlots():int {
      return Main.Game.world.myAvatar.houseitems.length;
    }
  }
}
