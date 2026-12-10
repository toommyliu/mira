package mira.game {
  import mira.Main;

  [BridgeNamespace("items")]
  public class Items {
    private static function quantity(item:Object):int {
      if (!item) {
        return 0;
      }

      return item.sType == "Class" ? 1 : int(item.iQty);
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
