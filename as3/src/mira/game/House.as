package mira.game {
  import mira.Main;

  [BridgeNamespace("house")]
  public class House {
    [BridgeIgnore]
    public static function find(selector:Object):Object {
      return ItemLookup.find(Main.Game.world.myAvatar.houseitems, selector);
    }

    [BridgeExport]
    public static function isOwn():Boolean {
      return Main.Game.world.isMyHouse();
    }

    [BridgeExport]
    public static function getItems():Array {
      var rows:Array = [];
      var me:Object = Player.avatar();
      if (!me) {
        return rows;
      }
      for each (var item:Object in me.houseitems) {
        rows.push(Inventory.row(item));
      }

      return rows;
    }

    [BridgeExport]
    public static function getQuantity(selector:Object):int {
      return ItemLookup.checkedQuantity(Player.hasAvatar() ? find(selector) : null);
    }

    [BridgeExport]
    public static function getItem(selector:Object):Object {
      var item:Object = Player.hasAvatar() ? find(selector) : null;
      return item ? Inventory.row(item) : null;
    }

    [BridgeExport]
    public static function getSlots():int {
      var me:Object = Player.avatar();
      return me ? me.objData.iHouseSlots : 0;
    }

    [BridgeExport]
    public static function getUsedSlots():int {
      var me:Object = Player.avatar();
      return me ? me.houseitems.length : 0;
    }

    [BridgeExport]
    public static function getAvailableSlots():int {
      var me:Object = Player.avatar();
      return me ? Math.max(0, int(me.objData.iHouseSlots) - me.houseitems.length) : 0;
    }
  }
}
