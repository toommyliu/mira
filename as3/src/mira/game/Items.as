package mira.game {
  import mira.Main;

  [BridgeNamespace("items")]
  public class Items {
    private static function quantity(item:Object):int {
      return item ? int(ItemLookup.quantity(item)) : 0;
    }

    [BridgeExport]
    public static function getEnhancementPatterns():Object {
      var names:Object = {};
      for each (var pattern:Object in Main.Game.world.enhp) {
        names[pattern.ID] = pattern.sName;
      }
      return names;
    }

    [BridgeExport]
    public static function locate(selector:Object):Object {
      if (!Player.hasAvatar()) {
        return null;
      }

      var world:Object = Main.Game.world;
      var avatar:Object = world.myAvatar;
      return {
        temp: quantity(ItemLookup.find(avatar.tempitems, selector)),
        inventory: quantity(ItemLookup.find(avatar.items, selector)),
        house: quantity(ItemLookup.find(avatar.houseitems, selector)),
        bank: Bank.isLoaded() ? quantity(ItemLookup.find(world.bankinfo.BankArray, selector)) : -1
      };
    }

    private static function collect(items:Array, wanted:Object, bank:Boolean, rows:Array):void {
      for each (var item:Object in items) {
        if (item && wanted[item.ItemID]) {
          rows.push({
            itemId: item.ItemID,
            quantity: ItemLookup.quantity(item),
            bank: bank,
            rank: item.sType == "Class" ? Main.Game.getRankFromPoints(int(item.iQty)) : null
          });
        }
      }
    }

    [BridgeExport]
    public static function holdings(ids:Array):Array {
      var rows:Array = [];
      var avatar:Object = Player.avatar();
      if (!avatar) {
        return rows;
      }

      var wanted:Object = {};
      for each (var id:int in ids) {
        wanted[id] = true;
      }
      collect(avatar.items, wanted, false, rows);
      collect(avatar.tempitems, wanted, false, rows);
      collect(avatar.houseitems, wanted, false, rows);
      if (Bank.isLoaded()) {
        collect(Main.Game.world.bankinfo.BankArray, wanted, true, rows);
      }
      return rows;
    }

    [BridgeExport]
    public static function held(selector:Object):Object {
      if (!Player.hasAvatar()) {
        return null;
      }

      var avatar:Object = Main.Game.world.myAvatar;
      var item:Object = ItemLookup.find(avatar.tempitems, selector)
        || ItemLookup.find(avatar.items, selector)
        || ItemLookup.find(avatar.houseitems, selector);
      if (!item) {
        return { itemId: 0, quantity: 0, maxStack: 0 };
      }

      return { itemId: int(item.ItemID), quantity: quantity(item), maxStack: int(item.iStk) };
    }
  }
}
