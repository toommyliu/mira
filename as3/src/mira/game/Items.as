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
    public static function locate(selector:Object, forFarm:Boolean):Object {
      if (!Player.hasAvatar()) {
        return null;
      }

      var world:Object = Main.Game.world;
      var avatar:Object = world.myAvatar;
      var temp:Object = ItemLookup.find(avatar.tempitems, selector);
      var bag:Object = ItemLookup.find(avatar.items, selector);
      var house:Object = ItemLookup.find(avatar.houseitems, selector);
      var stacks:Object = forFarm ? heldRow(temp || bag || house) : {};
      stacks.temp = quantity(temp);
      stacks.inventory = quantity(bag);
      stacks.house = quantity(house);
      stacks.bank = Bank.isLoaded() ? quantity(ItemLookup.find(world.bankinfo.BankArray, selector)) : -1;
      return stacks;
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
      return heldRow(item);
    }

    private static function heldRow(item:Object):Object {
      if (!item) {
        return { quantity: 0, maxStack: 0 };
      }

      return { itemId: item.ItemID, quantity: quantity(item), maxStack: int(item.iStk) };
    }
  }
}
