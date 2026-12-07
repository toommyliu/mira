package mira.game {
  import mira.Main;

  [BridgeNamespace("items")]
  public class Items {
    private static function quantity(items:Array, selector:Object):int {
      var item:Object = ItemLookup.find(items, selector);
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
        temp: quantity(avatar.tempitems, selector),
        inventory: quantity(avatar.items, selector),
        house: quantity(avatar.houseitems, selector),
        bank: Bank.isLoaded() ? quantity(world.bankinfo.BankArray, selector) : -1
      };
    }
  }
}
