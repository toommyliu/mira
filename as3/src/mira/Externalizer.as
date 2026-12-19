package mira
{
  import flash.external.ExternalInterface;
  import mira.generated.BridgeRegistryGenerated;

  public class Externalizer
  {
    public function init():void
    {
      BridgeRegistryGenerated.register(this);
      debug("Externalizer::init done.");
    }

    public function externalize(name:String, func:Function):void
    {
      ExternalInterface.addCallback(name, func);
    }

    public function call(name:String, ...rest):*
    {
      rest.unshift(name);
      return ExternalInterface.call.apply(null, rest);
    }

    public function debug(message:String):void
    {
      this.call("onDebug", message);
    }
  }
}
