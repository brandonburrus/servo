// Painting a full-screen ground can take a tenth of a second, so it stays off the main thread.
import { paintGround, type GroundScene } from './ground';

export interface GroundRequest {
  id: number;
  scene: GroundScene;
}

/** Without an image, the page paints the ground itself. */
export interface GroundReply {
  id: number;
  image?: ImageBitmap;
}

const reply = (message: GroundReply, transfer: Transferable[] = []) =>
  postMessage(message, { transfer });

addEventListener('message', ({ data: { id, scene } }: MessageEvent<GroundRequest>) => {
  let image: ImageBitmap | undefined;
  try {
    image = paintGround(scene, (width, height) => new OffscreenCanvas(width, height))?.transferToImageBitmap();
  } catch {
    // The page paints it instead.
  }
  if (image) reply({ id, image }, [image]);
  else reply({ id });
});
