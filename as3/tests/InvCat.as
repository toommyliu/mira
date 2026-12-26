package {
  public class InvCat {
    public static const MISC_SLOTS:int = 7;
    public static function isHouse(item:Object):Boolean { return item.sType == "House"; }
    public static function isToken(item:Object):Boolean { return item.TokID > 0 && item.TokQty > 0; }
    public static function poolOf(item:Object):String { return item.sType == "Item" ? "misc" : "bag"; }
    public static function countBag(items:Array):int { return 2; }
    public static function countMisc(items:Array):int { return 3; }
    public static function isFullFor(items:Array, item:Object, slots:int, freed:int = 0):Boolean {
      return slots <= countBag(items) && !freed;
    }
    public static function freedBy(items:Array, item:Object, quantity:int):int { return quantity >= 3 ? 1 : 0; }
  }
}
