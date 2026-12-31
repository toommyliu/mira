package mira.game {
  public class Names {
    internal static const NON_ASCII:RegExp = /[^\x00-\x7f]/;
    private static const PADDING:RegExp = /^\s+|\s+$/g;

    public static function matches(stored:Object, wanted:String):Boolean {
      var name:String = String(stored || "");
      if (name.length == wanted.length)
        return name.toLowerCase() == wanted;
      if (name.length < wanted.length)
        return false;

      // Flash lowercases one code unit at a time. A longer name can only match after trimming.
      var first:int = name.charCodeAt(0);
      var last:int = name.charCodeAt(name.length - 1);
      if (first > 32 && first < 127 && last > 32 && last < 127)
        return false;

      name = name.toLowerCase();
      return name.indexOf(wanted) >= 0 && name.replace(PADDING, "") == wanted;
    }
  }
}
