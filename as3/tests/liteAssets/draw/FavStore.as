package liteAssets.draw {
  public class FavStore {
    public static const listeners:Array = [];

    public static function addListener(listener:Function):void { listeners.push(listener); }
    public static function removeListener(listener:Function):void {
      var index:int = listeners.indexOf(listener);
      if (index >= 0) listeners.splice(index, 1);
    }

    public static function has(id:int):Boolean { return id == 1; }
  }
}
