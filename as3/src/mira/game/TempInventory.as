package mira.game {
  [BridgeNamespace("tempInventory")]
  public class TempInventory {
    private static function find(selector:Object):Object {
      var me:Object = Player.avatar();
      return me ? ItemLookup.find(me.tempitems, selector) : null;
    }

    private static function row(item:Object):Object {
      return {
        itemId: item.ItemID,
        name: item.sName,
        quantity: item.iQty,
        maxStack: item.iStk
      };
    }

    [BridgeExport]
    public static function getItems():Array {
      var rows:Array = [];
      var me:Object = Player.avatar();
      if (!me) {
        return rows;
      }
      for each (var item:Object in me.tempitems) {
        rows.push(row(item));
      }

      return rows;
    }

    [BridgeExport]
    public static function getQuantity(selector:Object):int {
      return ItemLookup.checkedQuantity(find(selector));
    }

    [BridgeExport]
    public static function getItem(selector:Object):Object {
      var item:Object = find(selector);
      return item ? row(item) : null;
    }
  }
}
